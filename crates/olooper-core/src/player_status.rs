//! Playback snapshot shared with frontend adapters.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerStatus {
    pub generation: u64,
    pub loaded: bool,
    pub path: Option<String>,
    pub playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub loop_start_ms: u64,
    pub loop_end_ms: u64,
    pub loop_enabled: bool,
    pub volume_pct: f32,
    pub speed_pct: f32,
    pub pitch_lock: bool,
    pub pitch_preparing: bool,
    pub pitch_error: Option<String>,
    pub loading: bool,
    pub boundary_pending: bool,
    pub load_error: Option<String>,
    pub position_frame: usize,
    pub loop_start_frame: usize,
    pub loop_end_frame: usize,
    pub total_frames: usize,
    pub loop_origin: String,
    pub loop_quality: f64,
    pub output_left_level_pct: f32,
    pub output_right_level_pct: f32,
    pub output_error: Option<String>,
    #[serde(default)]
    pub output_sample_rate: Option<u32>,
    #[serde(default)]
    pub output_buffer_frames: Option<u32>,
}

impl PlayerStatus {
    pub fn empty() -> Self {
        Self {
            loaded: false,
            generation: 0,
            path: None,
            playing: false,
            position_ms: 0,
            duration_ms: 0,
            loop_start_ms: 0,
            loop_end_ms: 0,
            loop_enabled: true,
            volume_pct: 80.0,
            speed_pct: 100.0,
            pitch_lock: false,
            pitch_preparing: false,
            pitch_error: None,
            loading: false,
            boundary_pending: false,
            load_error: None,
            position_frame: 0,
            loop_start_frame: 0,
            loop_end_frame: 0,
            total_frames: 0,
            loop_origin: "manual".to_string(),
            loop_quality: 1.0,
            output_left_level_pct: 0.0,
            output_right_level_pct: 0.0,
            output_error: None,
            output_sample_rate: None,
            output_buffer_frames: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_status_preserves_playback_defaults_and_json() {
        let json = serde_json::to_value(PlayerStatus::empty()).unwrap();
        assert_eq!(json["loaded"], false);
        assert_eq!(json["loop_enabled"], true);
        assert_eq!(json["volume_pct"], 80.0);
        assert_eq!(json["speed_pct"], 100.0);
        assert_eq!(json["loop_origin"], "manual");
        assert!(json["output_error"].is_null());
    }
}
