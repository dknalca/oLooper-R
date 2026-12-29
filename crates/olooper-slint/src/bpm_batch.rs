use olooper_core::{catalog::Track, library::Library};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Clone)]
pub(crate) struct MissingFile {
    pub(crate) track: Track,
    pub(crate) source: bool,
}

impl MissingFile {
    pub(crate) fn path(&self) -> &str {
        if self.source {
            &self.track.source_path
        } else {
            &self.track.file_path
        }
    }

    pub(crate) fn title(&self) -> &str {
        if self.source {
            &self.track.looper_name
        } else {
            &self.track.title
        }
    }
}

pub(crate) fn missing_files(tracks: &[Track], ids: &[i64]) -> Vec<MissingFile> {
    let mut missing = Vec::new();
    let mut containers = HashSet::new();
    let mut source_availability = HashMap::new();
    for track in tracks
        .iter()
        .filter(|track| ids.binary_search(&track.id).is_ok())
    {
        let container =
            matches!(track.source_type.as_str(), "swf" | "exe") && !track.source_path.is_empty();
        let missing_source = container
            && !*source_availability
                .entry(track.source_path.as_str())
                .or_insert_with(|| Path::new(&track.source_path).is_file());
        if missing_source && containers.insert((&track.source_path, &track.source_hash)) {
            missing.push(MissingFile {
                track: track.clone(),
                source: true,
            });
        }
        if !track.exists && !(missing_source && track.file_path == track.source_path) {
            missing.push(MissingFile {
                track: track.clone(),
                source: false,
            });
        }
    }
    missing
}

pub(crate) fn summarize(report: &olooper_core::bpm_jobs::BpmProgress) -> String {
    let state = match report.state.as_str() {
        "running" => "Reanalizando",
        "cancelled" => "Cancelado",
        "failed" => "Interrumpido",
        _ => "Finalizado",
    };
    let r = &report.report;
    format!(
        "{state} · {}/{} · {} actualizadas · {} protegidas · {} sin estimación · {} fallos · {} cambiaron durante el análisis",
        r.processed, r.total, r.updated, r.protected, r.no_estimate, r.failed, r.changed_since_start
    )
}

pub(crate) fn restore(library: &Library, id: i64, source: bool, path: &Path) -> Result<(), String> {
    if source {
        library.restore_missing_source(id, path)
    } else {
        library.restore_missing_audio_confirmed(id, path)
    }
}
