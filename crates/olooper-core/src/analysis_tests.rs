//! Estimator tests on synthetic signals. No hardware, no files.

use super::*;
use crate::audio::LoopBuffer;

#[test]
fn both_estimators_respect_cancellation_without_a_frontend() {
    let buffer = click_track(120.0, 8000);
    for context in [TempoContext::GeneralAudio, TempoContext::PerfectLoop4_4] {
        let calls = std::cell::Cell::new(0);
        assert!(estimate_checked(&buffer, context, || {
            calls.set(calls.get() + 1);
            true
        })
        .is_none());
        assert!(calls.get() > 0);
    }

    let calls = std::cell::Cell::new(0);
    assert!(estimate_checked(&buffer, TempoContext::PerfectLoop4_4, || {
        calls.set(calls.get() + 1);
        calls.get() >= 4
    })
    .is_none());
    assert_eq!(calls.get(), 4);
}

fn buf_from_mono(samples: Vec<i16>, rate: u32) -> LoopBuffer {
    LoopBuffer {
        samples,
        channels: 1,
        rate,
    }
}

/// Impulse train at `bpm`: one full-scale sample per beat, 8 s long.
fn click_track(bpm: f64, rate: u32) -> LoopBuffer {
    let period = (60.0 * rate as f64 / bpm).round() as usize;
    let n = rate as usize * 8;
    let mut s = vec![0i16; n];
    let mut i = 0;
    while i < n {
        s[i] = i16::MAX;
        i += period;
    }
    buf_from_mono(s, rate)
}

/// A four-beat phrase with a strong downbeat and quieter off-beats.
fn accented_click_track(bpm: f64, rate: u32) -> LoopBuffer {
    let period = (60.0 * rate as f64 / bpm).round() as usize;
    let n = rate as usize * 12;
    let mut samples = vec![0i16; n];
    let mut beat = 0;
    let mut i = 0;
    while i < n {
        samples[i] = match beat % 4 {
            0 => i16::MAX,
            2 => 22_000,
            _ => 10_000,
        };
        beat += 1;
        i += period;
    }
    buf_from_mono(samples, rate)
}

#[test]
fn general_audio_handles_phase_reversal_and_different_sample_rates() {
    let mut failures = Vec::new();
    for rate in [8000, 22050, 44100, 48000] {
        for bpm in [75.0, 87.5, 93.7, 100.0, 117.3, 120.0, 128.0] {
            let mono = click_track(bpm, rate);
            let stereo = LoopBuffer {
                samples: mono.samples.iter().flat_map(|&x| [x, -x]).collect(),
                channels: 2,
                rate,
            };
            for buf in [&mono, &stereo] {
                let result = estimate(buf);
                if !result.as_ref().is_some_and(|e| (e.bpm - bpm).abs() <= 0.6) {
                    failures.push((rate, bpm, buf.channels, result));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures: {failures:?}",
        failures.len()
    );
}

#[test]
fn padded_loops_with_accents_keep_their_tempo() {
    let mut failures = Vec::new();
    for bpm in [78.0, 85.0, 93.7, 100.0, 115.0, 123.0, 128.0] {
        for bars in [4, 8, 16] {
            let mut buf = perfect_loop(bpm, bars, 8000, true);
            buf.samples.resize(buf.samples.len() * 103 / 100, 0);
            let result = estimate_loop(&buf);
            if (result.bpm - bpm).abs() > 0.6 {
                failures.push((bpm, bars, result));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn loops_with_late_snares_and_swing_keep_their_bar_count() {
    let mut failures = Vec::new();
    for bpm in [78.0, 87.5, 93.7, 105.0, 115.0, 128.0] {
        for bars in [3, 4, 5, 8] {
            let beat = 480000.0 / bpm;
            let mut buf = perfect_loop(bpm, bars, 8000, false);
            buf.samples.fill(0);
            for n in 0..bars * 4 {
                let start = (n as f64 * beat).round() as usize;
                let snare = n % 2 == 1;
                buf.samples[start + if snare { 120 } else { 0 }] =
                    if snare { 28000 } else { 18000 };
                buf.samples[start + (beat * 0.61) as usize] = 9000;
            }
            let result = estimate_loop(&buf);
            if (result.bpm - bpm).abs() > 0.1 {
                failures.push((bpm, bars, result));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn click_120bpm_estimated() {
    let est = estimate(&click_track(120.0, 44100)).expect("no estimate");
    assert!((est.bpm - 120.0).abs() < 1.0, "got {}", est.bpm);
    assert!(
        est.confidence < 0.5,
        "unaccented clicks are tempo-ambiguous: {est:?}"
    );
}

#[test]
fn accented_four_beat_phrase_confidently_estimates_tempo() {
    let est = estimate(&accented_click_track(120.0, 44100)).expect("no estimate");
    assert!((est.bpm - 120.0).abs() < 1.0, "got {}", est.bpm);
    assert!(
        est.confidence >= 0.5,
        "distinct accents should resolve tempo: {est:?}"
    );
}

#[test]
fn click_90bpm_44100_estimated() {
    let est = estimate(&click_track(90.0, 44100)).expect("no estimate");
    assert!((est.bpm - 90.0).abs() < 1.0, "got {}", est.bpm);
}

#[test]
fn detected_double_or_half_time_is_normalized_to_library_range() {
    assert_eq!(normalize_bpm(60.0), Some(120.0));
    assert_eq!(normalize_bpm(180.0), Some(90.0));
    assert_eq!(normalize_bpm(128.0), Some(128.0));
}

#[test]
fn silence_yields_none() {
    assert!(estimate(&buf_from_mono(vec![0; 44100 * 2], 44100)).is_none());
}

#[test]
fn too_short_yields_none() {
    assert!(estimate(&buf_from_mono(vec![1000; 100], 8000)).is_none());
}

#[test]
fn noise_yields_none_or_low_confidence() {
    // Deterministic pseudo-noise: nothing periodic.
    let mut x: u32 = 0x12345678;
    let s: Vec<i16> = (0..44100 * 3)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 16) as i16 / 4
        })
        .collect();
    match estimate(&buf_from_mono(s, 44100)) {
        None => {}
        Some(e) => assert!(e.confidence < 0.5, "overconfident: {e:?}"),
    }
}

fn perfect_loop(bpm: f64, bars: usize, rate: u32, accented: bool) -> LoopBuffer {
    let frames = (f64::from(rate) * 240.0 * bars as f64 / bpm).round() as usize;
    let mut samples = vec![0; frames];
    for beat in 0..bars * 4 {
        let start = (beat as f64 * 60.0 * f64::from(rate) / bpm).round() as usize;
        let amplitude = if !accented || beat % 4 == 0 {
            30_000.0
        } else if beat % 4 == 2 {
            22_000.0
        } else {
            14_000.0
        };
        for offset in 0..(rate as usize / 50) {
            if let Some(sample) = samples.get_mut(start + offset) {
                *sample = (amplitude * (-(offset as f64) * 250.0 / f64::from(rate)).exp()) as i16;
            }
        }
    }
    buf_from_mono(samples, rate)
}

fn estimate_loop(buffer: &LoopBuffer) -> BpmEstimate {
    estimate_with_context(buffer, TempoContext::PerfectLoop4_4).expect("no loop estimate")
}

#[test]
fn exact_loop_durations_recover_fractional_tempi_at_multiple_rates_and_lengths() {
    for bpm in [90.0, 100.0, 117.3, 120.0, 128.0] {
        for rate in [8000, 22050, 44100, 48000] {
            for bars in [1, 2, 4, 8, 16] {
                let buffer = perfect_loop(bpm, bars, rate, true);
                let result = estimate_loop(&buffer);
                assert!(
                    (result.bpm - bpm).abs() <= 0.051,
                    "bpm={bpm} rate={rate} bars={bars}: {result:?}"
                );
                assert!((0.0..=1.0).contains(&result.confidence));
            }
        }
    }
}

#[test]
fn eight_step_phrases_and_fast_quarter_notes_choose_different_octaves() {
    for bpm in [120.0, 144.0, 160.0] {
        let fast = perfect_loop(bpm, 8, 12000, true);
        assert_eq!(estimate_loop(&fast).bpm, bpm);
        let mut syncopated = fast.clone();
        syncopated.samples.fill(0);
        let step = (720000.0 / bpm).round() as usize;
        // An eight-step pattern with a quieter subdivision on every step
        // and a different syncopated accent in each half of the bar.
        for n in 0..32 {
            let start = n * step;
            syncopated.samples[start] = 9000;
            match n % 8 {
                0 => syncopated.samples[start] = 30000,
                3 | 6 => syncopated.samples[start + step / 2] = 25000,
                _ => {}
            }
        }
        let result = estimate_loop(&syncopated);
        assert_eq!(result.bpm, bpm / 2.0, "{result:?}");
        assert!(result.confidence <= 0.49);
    }
}

#[test]
fn accented_loops_can_use_both_ends_of_the_preferred_range() {
    // Both tempos have whole-sample beat periods at this rate.
    for bpm in [59.0, 175.0] {
        let result = estimate_loop(&perfect_loop(bpm, 4, 20_650, true));
        assert_eq!(result.bpm, bpm, "{result:?}");
    }
}

#[test]
fn loop_tempo_handles_small_timing_variations_and_offbeat_hits() {
    let rate = 8000;
    let bpm = 93.7;
    let beat_frames = f64::from(rate) * 60.0 / bpm;
    let mut samples = vec![0; (beat_frames * 12.0).round() as usize];
    let mut timing = 12u32;
    for beat in 0..12 {
        for (subdivision, amplitude) in [(0.0, 20_000.0), (0.63, 7000.0)] {
            timing = timing.wrapping_mul(1664525).wrapping_add(1013904223);
            let jitter = ((timing >> 16) % 131) as isize - 65;
            let start = ((beat as f64 + subdivision) * beat_frames).round() as isize + jitter;
            let level = amplitude + f64::from(timing % 8000);
            for tail in 0..80 {
                if let Some(sample) = samples.get_mut((start + tail) as usize) {
                    *sample = (level * (-0.08 * tail as f64).exp()) as i16;
                }
            }
        }
    }
    // The unfiltered correlation selected 124.9 BPM (four bars instead of three).
    let result = estimate_loop(&buf_from_mono(samples, rate));
    assert_eq!(result.bpm, bpm, "{result:?}");
}

#[test]
fn small_export_padding_does_not_change_the_beat_tempo() {
    let rate = 8000;
    for (bpm, bars) in [(96.0, 1), (112.4, 4), (128.0, 3)] {
        let mut buffer = perfect_loop(bpm, bars, rate, true);
        let padding = buffer.samples.len() / 32;
        buffer
            .samples
            .splice(..0, std::iter::repeat_n(0, padding / 2));
        buffer
            .samples
            .resize(buffer.samples.len() + padding - padding / 2, 0);
        let result = estimate_loop(&buffer);
        assert!(
            (result.bpm - bpm).abs() <= 0.4,
            "{bpm} in {bars} bars: {result:?}"
        );
    }
}

#[test]
fn slow_loop_can_confirm_padding_with_a_repeat_below_the_tempo_search_range() {
    let mut buffer = perfect_loop(37.8, 2, 8000, true);
    buffer.samples.resize(buffer.samples.len() * 33 / 32, 0);
    let result = estimate_loop(&buffer);
    // The true period fits the search range, but a two-beat repeat is
    // slower than its 20 BPM floor. It still carries rhythmic evidence.
    // Display uses the double-time equivalent for a pulse this slow.
    assert!((result.bpm - 75.6).abs() <= 0.4, "{result:?}");
}

#[test]
fn three_and_five_bar_phrases_can_override_the_power_of_two_prior() {
    for (bpm, bars) in [(90.0, 3), (100.0, 5), (128.0, 3)] {
        let result = estimate_loop(&perfect_loop(bpm, bars, 44100, false));
        assert!(
            (result.bpm - bpm).abs() <= 0.051,
            "{bpm} in {bars} bars: {result:?}"
        );
    }
}

#[test]
fn stereo_duration_and_opposite_channel_polarity_preserve_loop_tempo() {
    let mono = perfect_loop(117.3, 4, 44100, true);
    let stereo = LoopBuffer {
        samples: mono
            .samples
            .iter()
            .flat_map(|sample| [*sample, -*sample])
            .collect(),
        channels: 2,
        rate: mono.rate,
    };
    let result = estimate_loop(&stereo);
    assert_eq!(result.bpm, estimate_loop(&mono).bpm);
    assert_eq!(result.confidence, estimate_loop(&mono).confidence);
}

#[test]
fn export_padding_does_not_slow_a_repeating_beat() {
    for (bpm, bars) in [(96., 1), (112.4, 4), (128., 3)] {
        let mut buf = perfect_loop(bpm, bars, 8000, true);
        let padding = buf.frames() / 64;
        buf.samples.splice(..0, std::iter::repeat_n(0, padding));
        buf.samples.extend(std::iter::repeat_n(0, padding));
        let result = estimate_loop(&buf);
        assert!((result.bpm - bpm).abs() <= 0.4, "{bpm}: {result:?}");
    }
}

#[test]
fn syncopated_eighth_notes_and_fast_quarters_choose_different_octaves() {
    for bpm in [120., 122., 130., 144., 160.] {
        let mut buf = perfect_loop(bpm, 8, 12000, true);
        assert_eq!(estimate_loop(&buf).bpm, bpm);
        buf.samples.fill(0);
        let step = 720000.0 / bpm;
        for n in 0..32 {
            let start = (n as f64 * step).round() as usize;
            buf.samples[start] = if n % 8 == 0 { 30000 } else { 9000 };
            if matches!(n % 8, 3 | 6) {
                buf.samples[start + (step / 2.).round() as usize] = 25000;
            }
        }
        let result = estimate_loop(&buf);
        assert_eq!(result.bpm, bpm / 2., "{result:?}");
        assert!(result.confidence <= 0.49);
    }
}

#[test]
fn plain_quarter_notes_keep_octave_ambiguity_visible() {
    let result = estimate_loop(&perfect_loop(100.0, 4, 44100, false));
    assert_eq!(result.bpm, 100.0);
    assert!(result.confidence < 0.5, "{result:?}");
}

#[test]
fn periodic_intro_does_not_make_a_long_nonperiodic_loop_confident() {
    let mut buffer = perfect_loop(120.0, 32, 8000, false);
    buffer.samples[8000 * 8..].fill(0);
    let result = estimate_loop(&buffer);
    assert!(result.confidence < 0.5, "{result:?}");
}

#[test]
fn loop_mode_rejects_invalid_silent_and_oversized_duration_inputs() {
    for buffer in [
        LoopBuffer {
            samples: vec![0; 16000],
            channels: 1,
            rate: 8000,
        },
        LoopBuffer {
            samples: vec![100; 8000],
            channels: 1,
            rate: 0,
        },
        LoopBuffer {
            samples: vec![100; 8000],
            channels: 0,
            rate: 8000,
        },
        LoopBuffer {
            samples: vec![100; 8001],
            channels: 2,
            rate: 8000,
        },
        LoopBuffer {
            samples: vec![100; (crate::audio::MAX_DURATION_MS / 1000 + 1) as usize],
            channels: 1,
            rate: 1,
        },
        LoopBuffer {
            samples: vec![100; 10],
            channels: 1,
            rate: 8000,
        },
    ] {
        assert!(estimate_with_context(&buffer, TempoContext::PerfectLoop4_4).is_none());
    }
}

#[test]
fn loop_noise_never_gets_high_confidence_from_duration_alone() {
    let mut x = 0x12345678u32;
    let samples = (0..8000 * 8)
        .map(|_| {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            (x >> 16) as i16 / 4
        })
        .collect();
    if let Some(result) =
        estimate_with_context(&buf_from_mono(samples, 8000), TempoContext::PerfectLoop4_4)
    {
        assert!(result.confidence < 0.5, "{result:?}");
    }
}

#[test]
fn sustained_loop_without_attacks_still_has_a_low_confidence_duration_suggestion() {
    // Constant-energy square tone, four bars / 9.6 seconds at 100 BPM.
    let samples = (0..76800)
        .map(|frame| if frame / 16 % 2 == 0 { 1000 } else { -1000 })
        .collect();
    let result = estimate_loop(&buf_from_mono(samples, 8000));
    assert_eq!(result.bpm, 100.0);
    assert!(result.confidence <= 0.2, "{result:?}");
}
