//! Types exchanged by BPM reanalysis jobs and their observers.

use crate::catalog::Track;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BpmScope {
    Library,
    CustomAudio,
    Looper { source_hash: String },
    Playlist { playlist_id: i64 },
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct BpmReport {
    pub total: usize,
    pub processed: usize,
    pub updated: usize,
    pub protected: usize,
    pub changed_since_start: usize,
    pub no_estimate: usize,
    pub failed: usize,
    pub unprocessed: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BpmProgress {
    pub job_id: String,
    pub library_root: PathBuf,
    pub state: String,
    pub report: BpmReport,
    pub current_track_id: Option<i64>,
    pub updated_track: Option<Track>,
    pub error: Option<String>,
}

impl BpmProgress {
    pub fn done(&self) -> bool {
        matches!(self.state.as_str(), "completed" | "cancelled" | "failed")
    }
}

#[derive(Default)]
struct ProgressThrottle(Option<std::time::Instant>);

impl ProgressThrottle {
    fn admit(&mut self, terminal: bool, now: std::time::Instant) -> bool {
        if terminal
            || self.0.is_none_or(|last| {
                now.duration_since(last) >= std::time::Duration::from_millis(150)
            })
        {
            self.0 = Some(now);
            true
        } else {
            false
        }
    }
}

struct Job {
    progress: Arc<Mutex<BpmProgress>>,
    cancel: Arc<AtomicBool>,
}

/// Coordinates one bounded, cancellable reanalysis independently of the catalog.
#[derive(Default)]
pub struct BpmJobs {
    job: Mutex<Option<Job>>,
}

impl BpmJobs {
    /// Reanalyse catalog tracks on the worker's own library connection.
    pub fn start_catalog(
        &self,
        root: PathBuf,
        ids: Vec<i64>,
        job_id: String,
        on_progress: impl Fn(&BpmProgress) + Send + 'static,
    ) -> Result<String, String> {
        self.start(
            root,
            ids,
            job_id,
            on_progress,
            |root, ids, progress, publish| {
                let library = crate::library::Library::open(root)?;
                process_tracks(&library, ids, progress, publish)
            },
        )
    }

    pub fn status(&self) -> Result<Option<BpmProgress>, String> {
        let job = self.job.lock().map_err(|error| error.to_string())?;
        job.as_ref()
            .map(|job| {
                job.progress
                    .lock()
                    .map(|progress| progress.clone())
                    .map_err(|error| error.to_string())
            })
            .transpose()
    }

    pub fn cancel(&self, job_id: &str) -> Result<(), String> {
        if let Some(job) = self.job.lock().map_err(|error| error.to_string())?.as_ref() {
            if job
                .progress
                .lock()
                .map_err(|error| error.to_string())?
                .job_id
                == job_id
            {
                job.cancel.store(true, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    pub fn cancel_root(&self, root: &Path) {
        if let Ok(job) = self.job.lock() {
            if let Some(job) = job.as_ref() {
                if job
                    .progress
                    .lock()
                    .is_ok_and(|progress| progress.library_root == root)
                {
                    job.cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    pub fn start(
        &self,
        root: PathBuf,
        ids: Vec<i64>,
        job_id: String,
        on_progress: impl Fn(&BpmProgress) + Send + 'static,
        process: impl FnOnce(
                &Path,
                &[i64],
                &mut BpmProgress,
                &mut dyn FnMut(&BpmProgress),
            ) -> Result<(), String>
            + Send
            + 'static,
    ) -> Result<String, String> {
        if job_id.is_empty()
            || job_id.len() > 128
            || !job_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_:".contains(&byte))
        {
            return Err("invalid BPM job ID".into());
        }
        let mut slot = self.job.lock().map_err(|error| error.to_string())?;
        if let Some(job) = slot.as_ref() {
            if !job
                .progress
                .lock()
                .map_err(|error| error.to_string())?
                .done()
            {
                return Err("A BPM analysis is already running".into());
            }
        }
        let progress = Arc::new(Mutex::new(BpmProgress {
            job_id: job_id.clone(),
            library_root: root.clone(),
            state: "running".into(),
            report: BpmReport {
                total: ids.len(),
                unprocessed: ids.len(),
                ..Default::default()
            },
            current_track_id: None,
            updated_track: None,
            error: None,
        }));
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_progress = progress.clone();
        let worker_cancel = cancel.clone();
        std::thread::Builder::new()
            .name("olooper-bpm".into())
            .spawn(move || {
                crate::cancellation::BPM_CONTEXT
                    .with(|flag| *flag.borrow_mut() = Some(worker_cancel.clone()));
                let mut value = worker_progress
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .clone();
                let mut throttle = ProgressThrottle::default();
                let mut publish = |value: &BpmProgress| {
                    *worker_progress
                        .lock()
                        .unwrap_or_else(|error| error.into_inner()) = value.clone();
                    if throttle.admit(value.done(), std::time::Instant::now()) {
                        on_progress(value);
                    }
                };
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    process(&root, &ids, &mut value, &mut publish)
                }))
                .unwrap_or_else(|_| Err("BPM worker failed unexpectedly".into()));
                value.state = if worker_cancel.load(Ordering::Relaxed) {
                    "cancelled"
                } else if result.is_err() {
                    "failed"
                } else {
                    "completed"
                }
                .into();
                value.error = result.err().filter(|_| value.state != "cancelled");
                value.current_track_id = None;
                value.updated_track = None;
                publish(&value);
                crate::cancellation::BPM_CONTEXT.with(|flag| *flag.borrow_mut() = None);
            })
            .map_err(|error| format!("cannot start BPM worker: {error}"))?;
        *slot = Some(Job { progress, cancel });
        Ok(job_id)
    }
}

/// Process a snapshot of track IDs, preserving committed counts on cancellation.
#[doc(hidden)]
pub fn process_tracks(
    library: &crate::library::Library,
    ids: &[i64],
    progress: &mut BpmProgress,
    publish: &mut (impl FnMut(&BpmProgress) + ?Sized),
) -> Result<(), String> {
    use crate::library::BpmOutcome;
    for id in ids {
        crate::check_cancelled()?;
        progress.current_track_id = Some(*id);
        progress.updated_track = None;
        publish(progress);
        match library.reanalyze_bpm_track(*id) {
            Ok(BpmOutcome::Updated(track)) => {
                progress.report.updated += 1;
                progress.updated_track = Some(*track);
            }
            Ok(BpmOutcome::Protected) => progress.report.protected += 1,
            Ok(BpmOutcome::Changed) => progress.report.changed_since_start += 1,
            Ok(BpmOutcome::NoEstimate) => progress.report.no_estimate += 1,
            Err(error) => {
                crate::check_cancelled()?;
                progress.report.failed += 1;
                if progress.report.errors.len() < 20 {
                    progress.report.errors.push(format!(
                        "Track {id}: {}",
                        error.chars().take(500).collect::<String>()
                    ));
                }
            }
        }
        progress.report.processed += 1;
        progress.report.unprocessed -= 1;
        publish(progress);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_emissions_are_time_bounded_and_terminal_is_never_suppressed() {
        let mut throttle = ProgressThrottle::default();
        let start = std::time::Instant::now();
        let admitted = (0..2000).filter(|_| throttle.admit(false, start)).count();
        assert_eq!(admitted, 1);
        assert!(!throttle.admit(false, start + std::time::Duration::from_millis(149)));
        assert!(throttle.admit(false, start + std::time::Duration::from_millis(150)));
        assert!(throttle.admit(true, start + std::time::Duration::from_millis(150)));
    }

    #[test]
    fn worker_runs_and_publishes_without_a_catalog_or_frontend() {
        let jobs = BpmJobs::default();
        let (sender, receiver) = std::sync::mpsc::channel();
        jobs.start(
            "/library".into(),
            vec![7],
            "job-1".into(),
            move |progress| {
                sender.send(progress.clone()).unwrap();
            },
            |_, ids, progress, _| {
                assert_eq!(ids, &[7]);
                progress.report.processed = 1;
                progress.report.unprocessed = 0;
                Ok(())
            },
        )
        .unwrap();
        let result = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(result.state, "completed");
        assert_eq!(result.report.processed, 1);
        assert_eq!(jobs.status().unwrap().unwrap().state, "completed");
    }

    #[test]
    fn cancellation_and_single_job_admission_are_independent_of_frontend() {
        let jobs = BpmJobs::default();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        jobs.start(
            "/library".into(),
            vec![1],
            "first".into(),
            move |progress| {
                event_tx.send(progress.clone()).unwrap();
            },
            move |_, _, _, _| {
                entered_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                crate::check_cancelled()
            },
        )
        .unwrap();
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert!(jobs
            .start(
                "/library".into(),
                vec![],
                "second".into(),
                |_| {},
                |_, _, _, _| Ok(())
            )
            .is_err());
        jobs.cancel("first").unwrap();
        release_tx.send(()).unwrap();
        let event = event_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(event.state, "cancelled");
        assert_eq!(event.report.unprocessed, 1);
        assert!(event.error.is_none());
    }

    #[test]
    fn worker_panic_is_reported_as_terminal_failure() {
        let jobs = BpmJobs::default();
        let (sender, receiver) = std::sync::mpsc::channel();
        jobs.start(
            "/library".into(),
            vec![],
            "panic".into(),
            move |progress| {
                sender.send(progress.clone()).unwrap();
            },
            |_, _, _, _| panic!("test worker failure"),
        )
        .unwrap();
        let event = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(event.state, "failed");
        assert_eq!(
            event.error.as_deref(),
            Some("BPM worker failed unexpectedly")
        );
    }

    #[test]
    fn scope_preserves_tagged_wire_format_and_rejects_extra_fields() {
        let scope: BpmScope =
            serde_json::from_str(r#"{"kind":"playlist","playlist_id":42}"#).unwrap();
        assert!(matches!(scope, BpmScope::Playlist { playlist_id: 42 }));
        assert!(serde_json::from_str::<BpmScope>(
            r#"{"kind":"playlist","playlist_id":42,"extra":true}"#
        )
        .is_err());
    }

    #[test]
    fn progress_serialization_preserves_terminal_event_fields() {
        let progress = BpmProgress {
            job_id: "job".into(),
            library_root: PathBuf::from("/library"),
            state: "completed".into(),
            report: BpmReport::default(),
            current_track_id: None,
            updated_track: None,
            error: None,
        };
        assert!(progress.done());
        let json = serde_json::to_value(progress).unwrap();
        assert_eq!(json["library_root"], "/library");
        assert_eq!(json["report"]["unprocessed"], 0);
        assert!(json["updated_track"].is_null());
    }
}
