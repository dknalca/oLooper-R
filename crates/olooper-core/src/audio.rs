//! Shared decoded-audio data used by the practice player.

/// Tracks longer than this are rejected (memory and practice-loop scope).
pub const MAX_DURATION_MINUTES: u64 = 16;
pub const MAX_DURATION_MS: u64 = MAX_DURATION_MINUTES * 60 * 1000;

/// Decoded, interleaved track audio.
#[derive(Debug, Clone)]
pub struct LoopBuffer {
    pub samples: Vec<i16>,
    pub channels: u16,
    pub rate: u32,
}

impl LoopBuffer {
    pub fn frames(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels as usize
        }
    }

    pub fn duration_ms(&self) -> u64 {
        if self.rate == 0 {
            0
        } else {
            self.frames() as u64 * 1000 / self.rate as u64
        }
    }

    /// Allocated sample memory, including retained capacity after trimming.
    pub fn memory_bytes(&self) -> usize {
        self.samples.capacity() * std::mem::size_of::<i16>()
    }
}

pub fn ms_to_frames(ms: u64, rate: u32) -> usize {
    if rate == 0 {
        0
    } else {
        usize::try_from(ms as u128 * rate as u128 / 1000).unwrap_or(usize::MAX)
    }
}

pub fn frames_to_ms(frames: usize, rate: u32) -> u64 {
    if rate == 0 {
        0
    } else {
        frames as u64 * 1000 / rate as u64
    }
}

/// Validate a loop region in milliseconds.
pub fn check_region(start_ms: u64, end_ms: u64, duration_ms: u64) -> Result<(), String> {
    if end_ms > duration_ms {
        return Err(format!(
            "loop end {end_ms} ms exceeds duration {duration_ms} ms"
        ));
    }
    if start_ms >= end_ms {
        return Err("loop start must be before loop end".to_string());
    }
    Ok(())
}

/// Find the closest zero crossing in a 10 ms window without changing PCM.
/// For stereo, searches on mono but penalizes candidates where any channel
/// has high discontinuity.
pub fn snap_zero_crossing(buf: &LoopBuffer, requested: usize) -> usize {
    let frames = buf.frames();
    if frames < 2 {
        return requested.min(frames);
    }
    let radius = (buf.rate as usize / 100).max(1);
    let lo = requested.saturating_sub(radius).min(frames - 1);
    let hi = requested.saturating_add(radius).min(frames - 1);
    let channels = buf.channels.max(1) as usize;
    let mono = |frame: usize| {
        (0..channels)
            .map(|channel| {
                buf.samples
                    .get(frame * channels + channel)
                    .copied()
                    .unwrap_or(0) as i32
            })
            .sum::<i32>()
            / channels as i32
    };
    let channel_discontinuity = |frame: usize| {
        (0..channels)
            .map(|ch| {
                let a = buf.samples.get(frame * channels + ch).copied().unwrap_or(0) as i32;
                let b = buf
                    .samples
                    .get((frame + 1) * channels + ch)
                    .copied()
                    .unwrap_or(0) as i32;
                (a - b).unsigned_abs()
            })
            .max()
            .unwrap_or(0)
    };
    let mut best: Option<(usize, u32, u32)> = None;
    for frame in lo..hi {
        let (a, b) = (mono(frame), mono(frame + 1));
        if (a <= 0 && b >= 0) || (a >= 0 && b <= 0) {
            let distance = (frame + 1).abs_diff(requested) as u32;
            let discontinuity = channel_discontinuity(frame);
            let candidate = (frame + 1, distance, discontinuity);
            if best.is_none_or(|current| (candidate.1, candidate.2) < (current.1, current.2)) {
                best = Some(candidate);
            }
        }
    }
    best.map(|(frame, _, _)| frame).unwrap_or_else(|| {
        (lo..=hi)
            .min_by_key(|frame| mono(*frame).unsigned_abs())
            .unwrap_or(requested.min(frames))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaved_frames_duration_and_allocated_memory() {
        let mut samples = Vec::with_capacity(16);
        samples.extend([1, 2, 3, 4, 5, 6, 7, 8]);
        let buffer = LoopBuffer {
            samples,
            channels: 2,
            rate: 4,
        };
        assert_eq!(buffer.frames(), 4);
        assert_eq!(buffer.duration_ms(), 1000);
        assert_eq!(buffer.memory_bytes(), buffer.samples.capacity() * 2);
    }

    #[test]
    fn invalid_rate_and_channel_count_have_zero_duration() {
        let mut buffer = LoopBuffer {
            samples: vec![1, 2],
            channels: 0,
            rate: 1,
        };
        assert_eq!(buffer.frames(), 0);
        assert_eq!(buffer.duration_ms(), 0);
        buffer.channels = 2;
        buffer.rate = 0;
        assert_eq!(buffer.duration_ms(), 0);
    }

    #[test]
    fn loop_timing_and_regions_preserve_boundaries() {
        assert_eq!(ms_to_frames(1500, 44100), 66150);
        assert_eq!(frames_to_ms(66150, 44100), 1500);
        assert_eq!(ms_to_frames(u64::MAX, 0), 0);
        assert_eq!(frames_to_ms(10, 0), 0);
        assert_eq!(ms_to_frames(u64::MAX, u32::MAX), usize::MAX);
        assert!(check_region(0, 5000, 5000).is_ok());
        assert_eq!(
            check_region(1000, 1000, 5000).unwrap_err(),
            "loop start must be before loop end"
        );
        assert_eq!(
            check_region(0, 6000, 5000).unwrap_err(),
            "loop end 6000 ms exceeds duration 5000 ms"
        );
    }

    #[test]
    fn zero_crossing_and_fallback_work_without_audio_device() {
        let mut buf = LoopBuffer {
            samples: vec![-10, -5, 5, 10],
            channels: 1,
            rate: 1000,
        };
        assert_eq!(snap_zero_crossing(&buf, 2), 2);
        buf.samples = vec![10, 5, 3, 8];
        assert_eq!(snap_zero_crossing(&buf, 2), 2);
        buf.samples.clear();
        assert_eq!(snap_zero_crossing(&buf, 99), 0);
    }
}
