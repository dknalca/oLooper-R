//! Pairwise octave diagnostic. Both hypotheses see exactly the same samples.
use super::{Bands, Frame};

const FAST_BAR: usize = 32;
const MIN_MARGIN: f64 = 0.04;

struct Evidence {
    subdivision: f64,
    pulse: f64,
    bar: f64,
    phrase: Option<f64>,
}

fn similarity(grid: &[Option<Bands>], lag: usize, pulse: bool) -> Option<f64> {
    if lag * 2 > grid.len() || grid.len() % lag != 0 {
        return None;
    }
    let (mut dot, mut energy, mut pairs) = (0., 0., 0);
    for (i, cell) in grid.iter().enumerate() {
        let (Some(a), Some(b)) = (cell, grid[(i + lag) % grid.len()]) else {
            continue;
        };
        pairs += 1;
        if pulse {
            let x = a.iter().sum::<f64>();
            let y = b.iter().sum::<f64>();
            dot += 2. * x * y;
            energy += x * x + y * y;
        } else {
            for (&x, y) in a.iter().zip(b) {
                dot += 2. * x * y;
                energy += x * x + y * y;
            }
        }
    }
    (pairs >= FAST_BAR && energy > 0.).then(|| dot / energy)
}

fn levels(grid: &[Option<Bands>], bar: usize) -> Option<Evidence> {
    let quarter = similarity(grid, bar / 4, true)?;
    let eighth = similarity(grid, bar / 8, true)?;
    let sixteenth = similarity(grid, bar / 16, true)?;
    let phrase = [2, 4, 8]
        .into_iter()
        .filter_map(|n| similarity(grid, n * bar, false))
        .reduce(f64::max);
    Some(Evidence {
        subdivision: (eighth + sixteenth) / 2.,
        pulse: quarter - eighth,
        bar: similarity(grid, bar, false)?,
        phrase,
    })
}

fn margin(slow: &Evidence, fast: &Evidence) -> f64 {
    let rhythm = 0.7 * (slow.pulse - fast.pulse) + 0.3 * (slow.subdivision - fast.subdivision);
    // Two fast bars are one slow bar; discount only half the overlap.
    let gain = |a: &Evidence, b: &Evidence| {
        let advantage = (a.bar - b.bar).max(0.);
        let overlap = (b.phrase.unwrap_or(0.) - b.bar).clamp(0., advantage);
        advantage - 0.5 * overlap
    };
    rhythm
        + (0.25 * (gain(slow, fast) - gain(fast, slow)))
            .clamp(-rhythm.abs() / 2., rhythm.abs() / 2.)
}

fn compare(frames: &[Frame], fast_bars: usize, cancelled: &impl Fn() -> bool) -> Option<f64> {
    if fast_bars < 4 || fast_bars % 2 != 0 {
        return None;
    }
    let n = fast_bars * FAST_BAR;
    let mut total = 0.;
    for phase in 0..4 {
        if cancelled() {
            return None;
        }
        let mut grid = vec![None; n];
        for f in frames {
            let i = (f.position * n as f64 + phase as f64 / 4.) as usize % n;
            let cell = grid[i].get_or_insert([0f64; 3]);
            for (v, x) in cell.iter_mut().zip(f.bands) {
                *v = v.max(x);
            }
        }
        total += margin(&levels(&grid, 2 * FAST_BAR)?, &levels(&grid, FAST_BAR)?);
    }
    Some(total / 4.)
}

fn pair(base: f64, seconds: f64) -> Option<(f64, usize, f64)> {
    (1..=(seconds * 175. / 480.) as usize)
        .filter_map(|bars| {
            let slow = 240. * bars as f64 / seconds;
            let distance = (base / slow - 1.)
                .abs()
                .min((base / (2. * slow) - 1.).abs());
            (slow >= 59. && distance <= 0.025).then_some((distance, bars, slow))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

pub(super) fn vote(
    base: f64,
    seconds: f64,
    frames: &[Frame],
    cancelled: &impl Fn() -> bool,
) -> Option<f64> {
    let (_, bars, slow) = pair(base, seconds)?;
    let delta = compare(frames, bars * 2, cancelled)?;
    if delta >= MIN_MARGIN && base > 1.5 * slow {
        Some(slow)
    } else if delta <= -MIN_MARGIN && base < 1.5 * slow {
        Some(2. * slow)
    } else {
        None
    }
}

#[cfg(test)]
pub(super) fn report(index: usize, base: f64, seconds: f64, frames: &[Frame]) {
    if let Some((_, bars, slow)) = pair(base, seconds) {
        let delta = compare(frames, bars * 2, &|| false);
        let choice = match delta {
            Some(d) if d >= MIN_MARGIN => "slow",
            Some(d) if d <= -MIN_MARGIN => "fast",
            _ => "abstain",
        };
        println!(
            "METER {index} {base} {slow:.2} {:.2} {:.5} {choice}",
            slow * 2.,
            delta.unwrap_or(f64::NAN)
        );
    }
}

#[test]
fn phrase_alone_cannot_choose_an_octave() {
    let a = Evidence {
        subdivision: 0.3,
        pulse: 0.4,
        bar: 0.9,
        phrase: Some(1.),
    };
    let b = Evidence {
        bar: 0.1,
        phrase: None,
        ..a
    };
    assert_eq!(margin(&a, &b), 0.);
    assert_eq!(margin(&b, &a), 0.);
}

#[test]
fn accented_pulses_survive_alternating_fills_and_rotation() {
    for (period, sign) in [(8, -1.), (16, 1.)] {
        for shift in [0, 5, 17] {
            let frames: Vec<_> = (0..512)
                .map(|i| {
                    let j = (i + shift) % 512;
                    let beat = j % period == 0;
                    Frame {
                        position: i as f64 / 512.,
                        bands: [
                            f64::from(beat && j / period % 2 == 0),
                            f64::from(beat && j / period % 2 == 1),
                            0.3 * f64::from(j % 64 == 3 || j % 64 == 45),
                        ],
                    }
                })
                .collect();
            assert!(compare(&frames, 16, &|| false).unwrap() * sign > MIN_MARGIN);
            assert_eq!(compare(&frames, 16, &|| true), None);
        }
    }
}

#[test]
fn insufficient_or_silent_data_has_no_vote() {
    assert_eq!(compare(&[], 16, &|| false), None);
    assert_eq!(similarity(&[Some([0.; 3]); 128], 32, false), None);
    assert_eq!(similarity(&[Some([1.; 3]); 128], 128, false), None);
    assert_eq!(compare(&[], 3, &|| false), None);
}
