use olooper_core::player_status::PlayerStatus;
use std::time::{Duration, Instant};

const MAX_EXTRAPOLATION: Duration = Duration::from_millis(100);
const DRIFT_CORRECTION: f64 = 0.12;
const MAX_CORRECTION_RATE: f64 = 0.5;

/// Interpolates the visual cursor between the audio engine's block updates.
/// This is only a display clock; it never changes the playback position.
#[derive(Default)]
pub struct Playhead {
    sample: Option<PlayerStatus>,
    frame: f64,
    tick: Option<Instant>,
    last_advance: Option<Instant>,
}

impl Playhead {
    /// Return the cursor position in thousandths of the track duration.
    /// `sample` is absent on frames where the engine has no new status.
    pub fn update(&mut self, now: Instant, sample: Option<PlayerStatus>) -> f32 {
        let elapsed = self
            .tick
            .replace(now)
            .map_or(Duration::ZERO, |tick| now - tick);
        self.advance(now, elapsed);
        if let Some(sample) = sample {
            self.synchronize(now, elapsed, sample);
        }
        self.sample
            .as_ref()
            .filter(|sample| sample.total_frames > 0)
            .map_or(0.0, |sample| {
                (1000.0 * self.frame / sample.total_frames as f64) as f32
            })
    }

    fn advance(&mut self, now: Instant, elapsed: Duration) {
        // Stop predicting if engine updates have stalled; otherwise the cursor
        // could continue moving while the actual audio is no longer advancing.
        if let Some(previous) = &self.sample {
            if previous.playing
                && self
                    .last_advance
                    .is_some_and(|last| now - last <= MAX_EXTRAPOLATION)
            {
                self.frame = wrap(
                    previous,
                    self.frame + elapsed.as_secs_f64() * frames_per_second(previous),
                );
            }
        }
    }

    fn synchronize(&mut self, now: Instant, elapsed: Duration, sample: PlayerStatus) {
        let actual = sample.position_frame as f64;
        let continuous = self
            .sample
            .as_ref()
            .is_some_and(|previous| same_playback(previous, &sample));
        if !continuous
            || self
                .sample
                .as_ref()
                .is_some_and(|previous| previous.position_frame != sample.position_frame)
        {
            self.last_advance = Some(now);
        }
        let error = position_error(&sample, actual, self.frame, continuous);
        let rate = frames_per_second(&sample);
        if !continuous || error.abs() > rate * MAX_EXTRAPOLATION.as_secs_f64() {
            // Seeking, pausing, a new track, or a large jump needs an immediate reset.
            self.frame = actual;
        } else {
            // Correct small drift gradually, without moving backwards during playback.
            let limit = elapsed.as_secs_f64() * rate * MAX_CORRECTION_RATE;
            let correction = (error * DRIFT_CORRECTION).clamp(-limit, limit);
            self.frame = wrap(&sample, self.frame + correction);
        }
        self.sample = Some(sample);
    }
}

/// Changes in transport state invalidate interpolation from the previous sample.
fn same_playback(previous: &PlayerStatus, current: &PlayerStatus) -> bool {
    previous.generation == current.generation
        && previous.playing
        && current.playing
        && previous.speed_pct == current.speed_pct
        && previous.loop_enabled == current.loop_enabled
        && previous.loop_start_frame == current.loop_start_frame
        && previous.loop_end_frame == current.loop_end_frame
}

fn position_error(status: &PlayerStatus, actual: f64, predicted: f64, continuous: bool) -> f64 {
    let error = actual - predicted;
    let loop_length = status
        .loop_end_frame
        .saturating_sub(status.loop_start_frame) as f64;
    if continuous
        && status.loop_enabled
        && loop_length > 0.0
        && actual >= status.loop_start_frame as f64
        && predicted >= status.loop_start_frame as f64
    {
        // Across a loop boundary, use the shorter circular distance.
        (error + loop_length / 2.0).rem_euclid(loop_length) - loop_length / 2.0
    } else {
        error
    }
}

fn frames_per_second(status: &PlayerStatus) -> f64 {
    // duration_ms and speed_pct both introduce a factor of 1000 / 100.
    10.0 * status.total_frames as f64 / status.duration_ms.max(1) as f64
        * f64::from(status.speed_pct)
}

fn wrap(status: &PlayerStatus, frame: f64) -> f64 {
    let start = status.loop_start_frame as f64;
    let end = status.loop_end_frame as f64;
    if status.loop_enabled && end > start && frame >= end {
        start + (frame - start).rem_euclid(end - start)
    } else {
        frame.clamp(0.0, status.total_frames as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advances_between_audio_blocks_wraps_and_resyncs_on_pause() {
        let mut clock = Playhead::default();
        let now = Instant::now();
        let mut sample = PlayerStatus::empty();
        sample.playing = true;
        sample.duration_ms = 1000;
        sample.total_frames = 1000;
        sample.loop_start_frame = 200;
        sample.loop_end_frame = 800;
        sample.position_frame = 768;
        assert_eq!(clock.update(now, Some(sample.clone())), 768.0);
        let at = |ms| now + Duration::from_millis(ms);
        assert!(clock.update(at(16), Some(sample.clone())) > 780.0);
        assert!((200.0..225.0).contains(&clock.update(at(40), None)));
        sample.playing = false;
        sample.position_frame = 215;
        assert_eq!(clock.update(at(48), Some(sample)), 215.0);
        assert_eq!(clock.update(at(64), None), 215.0);
    }

    #[test]
    fn stops_extrapolating_when_engine_stalls_and_resyncs_after_seek() {
        let mut clock = Playhead::default();
        let now = Instant::now();
        let mut sample = PlayerStatus::empty();
        sample.playing = true;
        sample.duration_ms = 1000;
        sample.total_frames = 1000;
        sample.position_frame = 100;
        assert_eq!(clock.update(now, Some(sample.clone())), 100.0);
        assert_eq!(clock.update(now + Duration::from_millis(50), None), 150.0);
        assert_eq!(clock.update(now + Duration::from_millis(150), None), 150.0);
        sample.position_frame = 700;
        assert_eq!(
            clock.update(now + Duration::from_millis(160), Some(sample)),
            700.0
        );
    }
}
