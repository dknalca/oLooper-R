use crate::{can_convert_to_mp3, time, TrackRow};
use olooper_core::catalog::Track;
use slint::{Model, ModelNotify, ModelTracker};
use std::sync::{Arc, RwLock};

/// Store unformatted display data once per catalog. Slint requests only the
/// rows it needs; search results carry indices into the same catalog.
pub(crate) struct TrackLabel {
    id: i64,
    title: String,
    looper: String,
    codec: String,
    storage_label: &'static str,
    duration_ms: i64,
    bpm: Option<f64>,
    available: bool,
    favorite: bool,
    can_convert: bool,
}

impl From<&Track> for TrackLabel {
    fn from(track: &Track) -> Self {
        Self {
            id: track.id,
            title: track.title.clone(),
            looper: track.looper_name.clone(),
            codec: track.codec.clone(),
            storage_label: match track.audio_storage.as_str() {
                "embedded" => "FROM SOURCE",
                "extracted" => "AUDIO",
                _ => "",
            },
            duration_ms: track.duration_ms,
            bpm: track.bpm,
            available: track.exists,
            favorite: track.favorite,
            can_convert: can_convert_to_mp3(track),
        }
    }
}

impl TrackLabel {
    pub(crate) fn row(&self) -> TrackRow {
        TrackRow {
            key: self.id.to_string().into(),
            title: self.title.as_str().into(),
            storage_label: self.storage_label.into(),
            format_label: self.codec.to_ascii_uppercase().into(),
            duration: time(self.duration_ms.max(0) as u64).into(),
            can_convert: self.can_convert,
            bpm: self
                .bpm
                .map_or_else(|| "—".into(), |bpm| format!("{bpm:.1}").into()),
            looper: self.looper.as_str().into(),
            available: self.available,
            favorite: self.favorite,
        }
    }
}

pub(crate) type TrackLabels = Arc<RwLock<Vec<TrackLabel>>>;

pub(crate) struct TrackView {
    labels: TrackLabels,
    indices: Vec<usize>,
}

impl TrackView {
    pub(crate) fn new(labels: TrackLabels, visible: &[usize]) -> Self {
        Self {
            labels,
            indices: visible.to_vec(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.indices.len()
    }

    pub(crate) fn position(&self, id: i64) -> Option<usize> {
        let labels = self.labels.read().unwrap();
        self.indices.iter().position(|&i| labels[i].id == id)
    }

    pub(crate) fn row_data(&self, row: usize) -> Option<TrackRow> {
        let index = *self.indices.get(row)?;
        Some(self.labels.read().unwrap()[index].row())
    }
}

pub(crate) struct TrackModel(TrackView, ModelNotify);

impl TrackModel {
    pub(crate) fn new(view: TrackView) -> Self {
        Self(view, ModelNotify::default())
    }

    pub(crate) fn position(&self, id: i64) -> Option<usize> {
        self.0.position(id)
    }

    pub(crate) fn row_changed(&self, row: usize, id: i64) {
        if self
            .0
            .indices
            .get(row)
            .is_some_and(|&index| self.0.labels.read().unwrap()[index].id == id)
        {
            self.1.row_changed(row);
        }
    }
}

impl Model for TrackModel {
    type Data = TrackRow;

    fn row_count(&self) -> usize {
        self.0.len()
    }

    fn row_data(&self, row: usize) -> Option<TrackRow> {
        self.0.row_data(row)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.1
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
