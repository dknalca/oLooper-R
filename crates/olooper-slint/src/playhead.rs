use olooper_core::player_status::PlayerStatus;
use std::time::{Duration, Instant};

const MAX_EXTRAPOLATION: Duration = Duration::from_millis(100);

#[derive(Default)]
pub struct Playhead {
    sample: Option<PlayerStatus>,
    frame: f64,
    tick: Option<Instant>,
    last_advance: Option<Instant>,
}

impl Playhead {
    pub fn update(&mut self, now: Instant, sample: Option<PlayerStatus>) -> f32 {
        let elapsed = self
            .tick
            .replace(now)
            .map_or(Duration::ZERO, |tick| now - tick);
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

        if let Some(sample) = sample {
            let actual = sample.position_frame as f64;
            let continuous = self.sample.as_ref().is_some_and(|previous| {
                previous.generation == sample.generation
                    && previous.playing
                    && sample.playing
                    && previous.speed_pct == sample.speed_pct
                    && previous.loop_enabled == sample.loop_enabled
                    && previous.loop_start_frame == sample.loop_start_frame
                    && previous.loop_end_frame == sample.loop_end_frame
            });
            if !continuous
                || self
                    .sample
                    .as_ref()
                    .is_some_and(|prev| prev.position_frame != sample.position_frame)
            {
                self.last_advance = Some(now);
            }
            let mut error = actual - self.frame;
            let loop_length = sample
                .loop_end_frame
                .saturating_sub(sample.loop_start_frame) as f64;
            if continuous
                && sample.loop_enabled
                && loop_length > 0.0
                && actual >= sample.loop_start_frame as f64
                && self.frame >= sample.loop_start_frame as f64
            {
                error = (error + loop_length / 2.0).rem_euclid(loop_length) - loop_length / 2.0;
            }
            let rate = frames_per_second(&sample);
            if !continuous || error.abs() > rate * MAX_EXTRAPOLATION.as_secs_f64() {
                self.frame = actual;
            } else {
                // Correct drift without stepping backwards during normal playback.
                self.frame = wrap(
                    &sample,
                    self.frame
                        + (error * 0.12).clamp(
                            -elapsed.as_secs_f64() * rate * 0.5,
                            elapsed.as_secs_f64() * rate * 0.5,
                        ),
                );
            }
            self.sample = Some(sample);
        }
        self.sample
            .as_ref()
            .filter(|sample| sample.total_frames > 0)
            .map_or(0.0, |sample| {
                (1000.0 * self.frame / sample.total_frames as f64) as f32
            })
    }
}

fn frames_per_second(status: &PlayerStatus) -> f64 {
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
}
