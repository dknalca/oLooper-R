//! Hardware-independent waveform peak calculation over decoded audio.

use crate::audio::LoopBuffer;
use serde::{Deserialize, Serialize};

/// Bounds for client-requested bucket counts (allocation safety).
pub const MIN_BUCKETS: usize = 64;
pub const MAX_BUCKETS: usize = 8192;
const CHECK_INTERVAL_FRAMES: usize = 65_536;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveformData {
    /// One 0.0–1.0 peak per bucket, in track order.
    pub peaks: Vec<f32>,
    pub duration_ms: u64,
    pub buckets: usize,
}

pub fn clamp_buckets(n: usize) -> usize {
    n.clamp(MIN_BUCKETS, MAX_BUCKETS)
}

/// Peak computation over already-decoded audio. Pure and hardware-free.
pub fn from_buffer(buf: &LoopBuffer, buckets: usize) -> WaveformData {
    match from_buffer_checked(buf, buckets, || Ok::<(), std::convert::Infallible>(())) {
        Ok(waveform) => waveform,
        Err(never) => match never {},
    }
}

/// Cooperatively stop obsolete derived work without changing sample arithmetic.
/// Checks are bounded by visited frames, not bucket count or per-frame locks.
pub fn from_buffer_checked<E>(
    buf: &LoopBuffer,
    buckets: usize,
    mut check: impl FnMut() -> Result<(), E>,
) -> Result<WaveformData, E> {
    check()?;
    let buckets = clamp_buckets(buckets);
    let frames = buf.frames();
    let ch = buf.channels.max(1) as usize;
    let mut peaks = vec![0f32; buckets];
    if frames == 0 {
        return Ok(WaveformData {
            peaks,
            duration_ms: 0,
            buckets,
        });
    }
    let mut remaining = CHECK_INTERVAL_FRAMES;
    for (i, bucket) in peaks.iter_mut().enumerate() {
        let start = i * frames / buckets;
        let end = ((i + 1) * frames / buckets).max(start + 1).min(frames);
        let mut max = 0f32;
        let mut frame = start;
        while frame < end {
            if remaining == 0 {
                check()?;
                remaining = CHECK_INTERVAL_FRAMES;
            }
            let chunk_end = frame.saturating_add(remaining).min(end);
            for f in frame..chunk_end {
                let mut mix = 0f32;
                for c in 0..ch {
                    mix += buf.samples.get(f * ch + c).copied().unwrap_or(0) as f32 / 32768.0;
                }
                max = max.max((mix / ch as f32).abs());
            }
            remaining -= chunk_end - frame;
            frame = chunk_end;
        }
        *bucket = max;
    }
    let global = peaks.iter().copied().fold(0f32, f32::max);
    if global > 0.0 {
        for p in &mut peaks {
            *p /= global;
        }
    }
    check()?;
    Ok(WaveformData {
        peaks,
        duration_ms: buf.duration_ms(),
        buckets,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_and_serializes_peaks_without_a_frontend() {
        let buffer = LoopBuffer {
            samples: vec![0, 16384, -32768, 0],
            channels: 1,
            rate: 4,
        };
        let result = from_buffer(&buffer, 1);
        assert_eq!(result.buckets, MIN_BUCKETS);
        assert_eq!(result.duration_ms, 1000);
        assert_eq!(result.peaks.iter().copied().fold(0.0, f32::max), 1.0);
        let json = serde_json::to_value(result).unwrap();
        assert_eq!(json["duration_ms"], 1000);
        assert_eq!(json["buckets"], MIN_BUCKETS);
    }

    #[test]
    fn stops_when_calculation_becomes_obsolete() {
        let buffer = LoopBuffer {
            samples: vec![1000; CHECK_INTERVAL_FRAMES * 2],
            channels: 1,
            rate: 44_100,
        };
        let mut checks = 0;
        let result = from_buffer_checked(&buffer, MIN_BUCKETS, || {
            checks += 1;
            if checks == 2 {
                Err("obsolete")
            } else {
                Ok(())
            }
        });
        assert_eq!(result.unwrap_err(), "obsolete");
        assert_eq!(checks, 2);
    }
}
