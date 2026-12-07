//! Catalog records shared by native frontends and the persistence layer.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: i64,
    pub title: String,
    pub looper_name: String,
    pub file_path: String,
    /// Virtual engine key for source-backed audio; otherwise equals file_path.
    pub playback_path: String,
    /// False when the file was moved/deleted outside the app.
    pub exists: bool,
    /// `extracted` audio file or `embedded` sound decoded from its SWF/EXE source.
    pub audio_storage: String,
    pub source_type: String,
    pub source_path: String,
    pub source_managed: bool,
    pub source_hash: String,
    pub source_sound_id: i64,
    pub codec: String,
    pub sample_rate: i64,
    pub channels: i64,
    pub duration_ms: i64,
    pub seek_samples: i64,
    pub trimmed_leading: i64,
    pub bpm: Option<f64>,
    pub bpm_confidence: Option<f64>,
    pub bpm_source: Option<String>,
    pub primary_cue_ms: i64,
    pub loop_start_ms: i64,
    pub loop_end_ms: i64,
    pub loop_enabled: bool,
    pub loop_start_frame: i64,
    pub loop_end_frame: i64,
    pub loop_origin: String,
    pub loop_quality: f64,
    pub loop_needs_review: bool,
    pub total_frames: i64,
    pub imported_at: i64,
    pub updated_at: i64,
    pub favorite: bool,
    pub tags: String,
    pub last_played_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    /// Track IDs in user-defined playback order; no audio is copied.
    pub track_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FailedSound {
    pub id: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportReport {
    pub looper: String,
    pub added: usize,
    pub already_there: usize,
    pub failed: Vec<FailedSound>,
    pub track_ids: Vec<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_preserves_track_order_in_json() {
        let playlist = Playlist {
            id: 1,
            name: "Set".into(),
            track_ids: vec![8, 2, 5],
        };
        let json = serde_json::to_value(&playlist).unwrap();
        assert_eq!(json["track_ids"], serde_json::json!([8, 2, 5]));
        assert_eq!(serde_json::from_value::<Playlist>(json).unwrap(), playlist);
    }

    #[test]
    fn import_report_keeps_existing_json_fields() {
        let report = ImportReport {
            looper: "example".into(),
            added: 1,
            already_there: 2,
            failed: vec![FailedSound {
                id: 3,
                reason: "bad sound".into(),
            }],
            track_ids: vec![4],
        };
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            serde_json::json!({
                "looper": "example", "added": 1, "already_there": 2,
                "failed": [{"id": 3, "reason": "bad sound"}], "track_ids": [4]
            })
        );
    }
}
