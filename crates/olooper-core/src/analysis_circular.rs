//! Shadow experiments only. Positions are fractions of the original loop.
use super::{LoopBuffer, SpectralEvidence, WINDOW_SECONDS};

#[path = "analysis_meter.rs"]
mod meter;

pub(super) fn vote(
    buf: &LoopBuffer,
    spectral: &SpectralEvidence,
    base: f64,
    cancelled: &impl Fn() -> bool,
) -> Option<f64> {
    meter::vote(
        base,
        buf.frames() as f64 / buf.rate as f64,
        &timeline(buf, spectral),
        cancelled,
    )
}

const STEPS: usize = 16;
type Bands = [f64; 3];

struct Frame {
    position: f64,
    bands: Bands,
}

fn timeline(buf: &LoopBuffer, spectral: &SpectralEvidence) -> Vec<Frame> {
    let length = buf.frames().min(buf.rate as usize * WINDOW_SECONDS);
    let last = buf.frames() - length;
    let starts = [0, last / 2, last];
    let hop = (buf.rate as usize / 86).max(1);
    let mut frames = Vec::new();
    for (w, window) in spectral.windows.iter().enumerate() {
        for i in 1..window.len() {
            let t = starts[w] + i * hop;
            // In overlaps use the window whose centre is closest.
            if w > 0 && 2 * t < starts[w - 1] + starts[w] + length
                || w + 1 < spectral.windows.len() && 2 * t >= starts[w] + starts[w + 1] + length
            {
                continue;
            }
            frames.push(Frame {
                position: t as f64 / buf.frames() as f64,
                bands: [
                    spectral.kick_windows[w][i] as f64,
                    (spectral.backbeat_windows[w][i] as f64).sqrt(),
                    spectral.hat_windows[w][i] as f64,
                ],
            });
        }
    }
    for band in 0..3 {
        let peak = frames.iter().map(|f| f.bands[band]).fold(0., f64::max);
        if peak > 0. {
            for frame in &mut frames {
                frame.bands[band] /= peak;
            }
        }
    }
    frames
}

fn repetition(grid: &[Option<Bands>]) -> Option<f64> {
    if grid.len() < 2 * STEPS {
        return None;
    }
    let mut dot = 0.;
    let mut energy = 0.;
    let mut pairs = 0;
    for (i, cell) in grid.iter().enumerate() {
        let (Some(a), Some(b)) = (cell, grid[(i + STEPS) % grid.len()]) else {
            continue;
        };
        pairs += 1;
        for (&x, y) in a.iter().zip(b) {
            dot += 2. * x * y;
            energy += x * x + y * y;
        }
    }
    (pairs >= STEPS && energy > 0.).then(|| dot / energy)
}

fn circular(frames: &[Frame], bars: usize, cancelled: &impl Fn() -> bool) -> Option<f64> {
    let mut best = None;
    // Whole-step rotations leave repetition invariant. Try fractional offsets
    // too, so that a transient split across a boundary can be reunited.
    for shift in 0..4 {
        if cancelled() {
            return None;
        }
        let n = bars * STEPS;
        let mut grid = vec![None; n];
        for frame in frames {
            let i = (frame.position * n as f64 + shift as f64 / 4.) as usize % n;
            let cell = grid[i].get_or_insert([0f64; 3]);
            for (value, x) in cell.iter_mut().zip(frame.bands) {
                *value = value.max(x);
            }
        }
        if let Some(score) = repetition(&grid) {
            best = Some(score.max(best.unwrap_or(0.)));
        }
    }
    best
}

// Keep local maxima, with a 45 ms refractory period per band. These are
// proxies for drums, not isolated instrument tracks.
fn events(frames: &[Frame], seconds: f64) -> [Vec<(f64, f64)>; 3] {
    std::array::from_fn(|band| {
        let mut peaks: Vec<(f64, f64)> = Vec::new();
        for (i, frame) in frames.iter().enumerate() {
            let x = frame.bands[band];
            if x < 0.15
                || i > 0 && frames[i - 1].bands[band] >= x
                || frames.get(i + 1).is_some_and(|next| next.bands[band] > x)
            {
                continue;
            }
            if let Some(last) = peaks.last_mut() {
                if (frame.position - last.0) * seconds < 0.045 {
                    if x > last.1 {
                        *last = (frame.position, x);
                    }
                    continue;
                }
            }
            peaks.push((frame.position, x));
        }
        peaks
    })
}

fn drum_score(
    peaks: &[Vec<(f64, f64)>; 3],
    bars: usize,
    cancelled: &impl Fn() -> bool,
) -> Option<f64> {
    if peaks[0].len() < 2 || peaks[1].len() < 2 {
        return None;
    }
    let mut best = 0f64;
    // Two beats cover all distinct kick/snare phases. Score the fraction
    // of event weight explained, not the number of grid lines hit.
    for phase in 0..32 {
        if cancelled() {
            return None;
        }
        let fit = |band: usize, offset: f64, period: f64| {
            let mut weight = 0.;
            let mut matched = 0.;
            for &(t, strength) in &peaks[band] {
                let beat = t * bars as f64 * 4. - phase as f64 / 16. - offset;
                let distance = (beat - period * (beat / period).round()).abs();
                matched += strength * (1. - distance / 0.25).max(0.);
                weight += strength;
            }
            matched / weight.max(f64::EPSILON)
        };
        let body = (fit(0, 0., 2.) * fit(1, 1., 2.)).sqrt();
        best = best.max(
            body * if peaks[2].is_empty() {
                1.
            } else {
                0.9 + 0.1 * fit(2, 0., 0.5)
            },
        );
    }
    Some(best)
}

#[test]
fn shifted_drums_resolve_octaves_with_swing_and_extra_kick() {
    let frames: Vec<_> = (0..1600)
        .map(|i| Frame {
            position: i as f64 / 1600.,
            bands: [
                f64::from(i % 200 == 23 || i == 98),
                f64::from(i % 200 == 125),
                f64::from(matches!(i % 100, 23 | 84)),
            ],
        })
        .collect();
    let mut peaks = events(&frames, 8.);
    let score = |n| drum_score(&peaks, n, &|| false).unwrap();
    assert!(score(4) > 0.8 && score(2) < 0.4 && score(8) < 0.4);
    assert_eq!(drum_score(&peaks, 4, &|| true), None);
    peaks[1].clear();
    assert_eq!(drum_score(&peaks, 4, &|| false), None);
}

#[test]
#[ignore = "requires OLOOPER_TEMPO_SWF and OLOOPER_TEMPO_HASH"]
fn compare_wave_grids() {
    let path = std::env::var("OLOOPER_TEMPO_SWF").unwrap();
    let hash = std::env::var("OLOOPER_TEMPO_HASH").unwrap();
    let sounds = crate::import::swf::parse(&std::fs::read(&path).unwrap())
        .unwrap()
        .sounds;
    for (index, sound) in sounds.iter().enumerate() {
        let buf =
            crate::embedded::decode_embedded_sound_file(&path, "swf", sound.id, &hash).unwrap();
        let base = crate::analysis::loop_tempo::estimate(&buf, &|| false).unwrap();
        let seconds = buf.frames() as f64 / buf.rate as f64;
        let spectral = SpectralEvidence::analyze(&buf, &|| false).unwrap();
        let frames = timeline(&buf, &spectral);
        meter::report(index + 1, base.bpm, seconds, &frames);
        let peaks = events(&frames, seconds);
        for bars in 1..=(seconds * 300. / 240.) as usize {
            let bpm = 240. * bars as f64 / seconds;
            if bpm < 20. {
                continue;
            }
            let repeat = circular(&frames, bars, &|| false);
            let drums = drum_score(&peaks, bars, &|| false);
            println!(
                "GRID {} {} {} {:.1} {} {:.1} {:.4} {:.4}",
                index + 1,
                sound.id,
                base.bpm,
                base.confidence,
                bars,
                bpm,
                repeat.unwrap_or(-1.),
                drums.unwrap_or(-1.)
            );
        }
    }
}

#[test]
fn closing_pair_counts_but_missing_bars_do_not() {
    let mut grid = vec![None; 3 * STEPS];
    grid[..STEPS].fill(Some([1., 0., 0.]));
    grid[2 * STEPS..].fill(Some([1., 0., 0.]));
    assert_eq!(repetition(&grid), Some(1.));
    grid[STEPS..2 * STEPS].fill(Some([0., 1., 0.]));
    assert_eq!(repetition(&grid), Some(1. / 3.));
    assert_eq!(repetition(&grid[..STEPS]), None);
}

#[test]
fn shifted_phrase_beats_incompatible_grid() {
    let frames: Vec<_> = (0..640)
        .map(|i| Frame {
            position: i as f64 / 640.,
            bands: [f64::from(i % 160 == 17), f64::from(i % 160 == 97), 0.],
        })
        .collect();
    assert_eq!(circular(&frames, 4, &|| false), Some(1.));
    assert!(circular(&frames, 3, &|| false).unwrap() < 0.5);
    assert_eq!(circular(&frames, 4, &|| true), None);
}
