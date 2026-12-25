//! Bounded import admission and sequential worker, independent of a frontend.
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender};

use crate::cancellation::{
    import_unmark_cancelled, CANCELLED_IMPORTS, EARLY_CANCELLATIONS, IMPORT_CONTEXT,
};
use crate::library::{CustomReport, ImportReport, Library};
use serde::Serialize;

/// Parse a bounded SWF or projector input without executing it.
pub fn parse_container(
    data: &[u8],
    exe: bool,
) -> Result<(crate::import::swf::SwfSounds, Option<i64>, Option<i64>), String> {
    let (sounds, offset, length) = if exe {
        let found = crate::import::exe::locate(data)
            .map_err(|error| crate::import::exe::user_message(&error))?;
        let sounds = crate::import::swf::parse(&data[found.offset..found.offset + found.length])
            .map_err(|error| crate::import::swf::user_message(&error))?;
        (sounds, Some(found.offset as i64), Some(found.length as i64))
    } else {
        let sounds = crate::import::swf::parse(data)
            .map_err(|error| crate::import::swf::user_message(&error))?;
        (sounds, None, None)
    };
    if sounds.sounds.is_empty() {
        let reasons = sounds
            .skipped
            .iter()
            .take(3)
            .map(|sound| {
                format!(
                    "sound {} (codec {}): {}",
                    sound.id, sound.format, sound.reason
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(if reasons.is_empty() {
            "No supported audio found in this SWF/EXE.".to_string()
        } else {
            format!(
                "No supported audio found. {} sound(s) skipped: {reasons}",
                sounds.skipped.len()
            )
        });
    }
    Ok((sounds, offset, length))
}

pub type ContainerImportResult = Result<ImportReport, (ImportReport, String)>;

/// Keep committed results even if associating a source folder fails.
pub fn associate_container_source(
    lib: &Library,
    path: &str,
    source_hash: &str,
    result: ContainerImportResult,
) -> ContainerImportResult {
    let report = match &result {
        Ok(report) | Err((report, _)) => report,
    };
    if report.added + report.already_there == 0 {
        return result;
    }
    let complete = matches!(&result, Ok(report) if report.failed.is_empty());
    match lib.record_folder_source(path, source_hash, complete) {
        Ok(()) => result,
        Err(error) => {
            let association_error =
                format!("Audio imported, but folder association failed: {error}");
            match result {
                Ok(report) => Err((report, association_error)),
                Err((report, previous)) => {
                    Err((report, format!("{previous}; {association_error}")))
                }
            }
        }
    }
}

/// Import an SWF/projector on the worker's own connection, reporting the same
/// progress and partial results to any frontend.
pub fn run_container_job(
    job: &ImportJob,
    exe: bool,
    checkpoint: &mut ImportCheckpoint,
    emit: impl Fn(ImportProgress),
) {
    let path = job.paths.first().map(String::as_str).unwrap_or("");
    let progress = |stage: &str, current: usize, total: usize, detail: &str, done, error| {
        emit(ImportProgress {
            job_id: job.job_id.clone(),
            stage: stage.into(),
            current,
            total,
            detail: detail.into(),
            done,
            error,
            report: None,
            custom_report: None,
        });
    };
    let fail = |error| progress("failed", 0, 0, path, true, Some(error));
    if crate::cancellation::import_cancelled(&job.job_id) {
        fail("import cancelled".into());
        return;
    }
    progress(
        if job.copy_source {
            "copying source"
        } else {
            "reading source"
        },
        0,
        0,
        path,
        false,
        None,
    );
    let data = match crate::bounded_io::read(path, 512 * 1024 * 1024) {
        Ok(data) => data,
        Err(error) => {
            fail(error);
            return;
        }
    };
    progress("analyzing", 0, 0, path, false, None);
    let source_type = if exe { "exe" } else { "swf" };
    let (sounds, exe_offset, exe_length) = match parse_container(&data, exe) {
        Ok(parsed) => parsed,
        Err(error) => {
            fail(error);
            return;
        }
    };
    crate::audio_log::write(&format!(
        "container_import_parsed source_type={source_type} bytes={} sounds={} skipped={} extract_audio={} copy_source={}",
        data.len(), sounds.sounds.len(), sounds.skipped.len(), job.extract_audio, job.copy_source,
    ));
    let lib = match Library::open(&job.root) {
        Ok(lib) => lib,
        Err(error) => {
            fail(error);
            return;
        }
    };
    let source_hash = crate::library::sha256_hex(&data);
    if crate::cancellation::import_cancelled(&job.job_id) {
        fail("import cancelled".into());
        return;
    }
    let (copied_path, created) = if job.copy_source {
        match copy_dropped_source(&job.root, path, &data) {
            Ok(copy) => copy,
            Err(error) => {
                fail(error);
                return;
            }
        }
    } else {
        (path.to_string(), false)
    };
    struct CopyCleanup<'a> {
        library: &'a Library,
        path: &'a str,
        created: bool,
    }
    impl Drop for CopyCleanup<'_> {
        fn drop(&mut self) {
            if self.created && self.library.source_reference_count(self.path).ok() == Some(0) {
                let _ = std::fs::remove_file(self.path);
            }
        }
    }
    let _cleanup = CopyCleanup {
        library: &lib,
        path: &copied_path,
        created,
    };
    let mut report_progress = |stage: &str, current: usize, total: usize| {
        if crate::cancellation::import_cancelled(&job.job_id) {
            return Err("import cancelled".to_string());
        }
        progress(stage, current, total, &copied_path, false, None);
        Ok(())
    };
    let name = std::path::Path::new(&copied_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("looper");
    let report = if job.extract_audio {
        lib.import_sounds_with_cover_and_progress_mode(
            name,
            source_type,
            &copied_path,
            &source_hash,
            exe_offset,
            exe_length,
            &sounds.sounds,
            sounds.cover_image.as_deref(),
            true,
            job.copy_source,
            &mut report_progress,
        )
    } else {
        lib.import_embedded_sounds_with_cover_and_progress(
            name,
            source_type,
            &copied_path,
            &source_hash,
            job.copy_source,
            exe_offset,
            exe_length,
            &sounds.sounds,
            sounds.cover_image.as_deref(),
            &mut report_progress,
        )
    };
    checkpoint.total = sounds.sounds.len() + sounds.skipped.len();
    checkpoint.report = Some(match &report {
        Ok(report) | Err((report, _)) => report.clone(),
    });
    let skipped = || {
        sounds
            .skipped
            .iter()
            .map(|sound| crate::library::FailedSound {
                id: sound.id as i64,
                reason: sound.reason.to_string(),
            })
    };
    let report = match report {
        Ok(mut report) => {
            report.failed.extend(skipped());
            Ok(report)
        }
        Err((mut report, error)) => {
            report.failed.extend(skipped());
            Err((report, error))
        }
    };
    checkpoint.report = Some(match &report {
        Ok(report) | Err((report, _)) => report.clone(),
    });
    let imported_tracks = match &report {
        Ok(report) | Err((report, _)) => report.added + report.already_there,
    };
    let report = associate_container_source(&lib, path, &source_hash, report);
    if imported_tracks > 0 {
        if let Some(cover) = sounds.cover_image.as_deref() {
            if let Err(error) = lib.save_group_cover(&source_hash, cover) {
                eprintln!("[oLooper] SWF cover was not saved: {error}");
            }
        }
    }
    let (report, detail, error) = match report {
        Ok(report) => (report, copied_path.clone(), None),
        Err((partial, error)) => {
            let processed = partial.added + partial.already_there + partial.failed.len();
            let detail = format!("{error}: {processed}/{} sounds processed", checkpoint.total);
            (partial, detail, Some(error))
        }
    };
    emit(ImportProgress {
        job_id: job.job_id.clone(),
        stage: "complete".into(),
        current: report.added + report.already_there + report.failed.len(),
        total: checkpoint.total,
        detail,
        done: true,
        error,
        report: Some(report),
        custom_report: None,
    });
}

/// Tablist data access is supplied by the frontend adapter. In particular, a
/// provider may need a webview to obtain Firebase App Check credentials.
pub trait TablistProvider {
    fn resolve(&self, input: &str) -> Result<TablistPage, String>;
    fn cover(&self, path: &str, referrer: &str) -> Result<Vec<u8>, String>;
    fn track(&self, track: &TablistTrack, referrer: &str) -> Result<Vec<u8>, String>;
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TablistTrack {
    pub id: String,
    pub title: String,
    pub path: String,
    pub bpm: Option<f64>,
    pub extension: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TablistPage {
    pub title: String,
    pub path: String,
    pub cover_path: Option<String>,
    pub tracks: Vec<TablistTrack>,
}

pub fn run_tablist_job(
    job: &ImportJob,
    checkpoint: &mut ImportCheckpoint,
    provider: &impl TablistProvider,
    emit: impl Fn(ImportProgress),
) {
    let input = job.paths.first().map(String::as_str).unwrap_or("");
    let progress = |stage: &str, current: usize, total: usize, detail: &str, done, error| {
        emit(ImportProgress {
            job_id: job.job_id.clone(),
            stage: stage.into(),
            current,
            total,
            detail: detail.into(),
            done,
            error,
            report: None,
            custom_report: None,
        });
    };
    let fail = |error| progress("failed", 0, 0, input, true, Some(error));
    if crate::cancellation::import_cancelled(&job.job_id) {
        fail("import cancelled".into());
        return;
    }
    progress("looking up Tablist looper", 0, 0, input, false, None);
    let page = match provider.resolve(input) {
        Ok(page) => page,
        Err(error) => {
            fail(error);
            return;
        }
    };
    let lib = match Library::open(&job.root) {
        Ok(lib) => lib,
        Err(error) => {
            fail(error);
            return;
        }
    };
    let group_hash = crate::library::sha256_hex(page.path.as_bytes());
    let referrer = format!("https://tablist.net/{}", page.path);
    let cover = job
        .cover_path
        .as_deref()
        .or(page.cover_path.as_deref())
        .and_then(|path| match provider.cover(path, &referrer) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                eprintln!("[oLooper] Tablist cover was not downloaded: {error}");
                None
            }
        });
    let total = page.tracks.len();
    checkpoint.total = total;
    checkpoint.custom_report = Some(Vec::with_capacity(total));
    let reports = checkpoint
        .custom_report
        .as_mut()
        .expect("initialized above");
    let mut cancellation = None;
    for (index, track) in page.tracks.iter().enumerate() {
        if crate::cancellation::import_cancelled(&job.job_id) {
            cancellation = Some("import cancelled".to_string());
            break;
        }
        progress(
            "downloading Tablist track",
            index,
            total,
            &track.title,
            false,
            None,
        );
        let bytes = match provider.track(track, &referrer) {
            Ok(bytes) => bytes,
            Err(error) => {
                reports.push(CustomReport {
                    file: track.title.clone(),
                    added: false,
                    track_id: None,
                    bpm: track.bpm,
                    bpm_confidence: None,
                    error: Some(error),
                });
                continue;
            }
        };
        reports.push(lib.import_tablist_track(
            &page.title,
            &group_hash,
            input,
            &track.id,
            &track.title,
            &track.extension,
            &bytes,
            track.bpm,
        ));
        progress(
            "importing Tablist track",
            index + 1,
            total,
            &track.title,
            false,
            None,
        );
    }
    if reports.iter().any(|report| report.track_id.is_some()) {
        if let Some(cover) = cover.as_deref() {
            if let Err(error) = lib.save_group_cover(&group_hash, cover) {
                eprintln!("[oLooper] Tablist cover was not saved: {error}");
            }
        }
    }
    let added = reports.iter().filter(|report| report.added).count();
    emit(ImportProgress {
        job_id: job.job_id.clone(),
        stage: "complete".into(),
        current: reports.len(),
        total,
        detail: format!("{added} of {total} Tablist track(s) imported"),
        done: true,
        error: cancellation,
        report: None,
        custom_report: Some(reports.clone()),
    });
}

/// Copy a container into the library without following an escaping directory
/// symlink or replacing an existing source.
pub fn copy_dropped_source(
    root: &std::path::Path,
    path: &str,
    data: &[u8],
) -> Result<(String, bool), String> {
    let source_dir = root.join("loopersFlash");
    std::fs::create_dir_all(&source_dir)
        .map_err(|e| format!("cannot create loopersFlash inside the selected library: {e}"))?;
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    let canonical_source = source_dir.canonicalize().map_err(|e| e.to_string())?;
    if !canonical_source.starts_with(canonical_root) {
        return Err("source-copy directory escapes the library".into());
    }
    let source = std::path::Path::new(path);
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("looper");
    let ext = source
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "swf" | "exe") {
        return Err("only .swf and .exe files can be copied to loopersFlash".to_string());
    }
    let stem = crate::library::sanitize_name(stem);
    for n in 1..10_000 {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let dest = source_dir.join(format!("{stem}{suffix}.{ext}"));
        if dest.exists() {
            if crate::bounded_io::read(&dest, 512 * 1024 * 1024)
                .ok()
                .as_deref()
                == Some(data)
            {
                return Ok((dest.to_string_lossy().to_string(), false));
            }
            continue;
        }
        use std::io::{Read, Seek, SeekFrom, Write};
        let mut tmp = tempfile::NamedTempFile::new_in(&source_dir)
            .map_err(|e| format!("cannot create temporary source copy: {e}"))?;
        tmp.write_all(data)
            .and_then(|_| tmp.as_file_mut().sync_all())
            .and_then(|_| tmp.seek(SeekFrom::Start(0)).map(|_| ()))
            .map_err(|e| format!("cannot copy source: {e}"))?;
        let mut verified = [0u8; 64 * 1024];
        for chunk in data.chunks(verified.len()) {
            crate::check_cancelled()?;
            tmp.read_exact(&mut verified[..chunk.len()])
                .map_err(|e| format!("cannot verify source copy: {e}"))?;
            if &verified[..chunk.len()] != chunk {
                return Err("cannot verify source copy".into());
            }
        }
        match tmp.persist_noclobber(&dest) {
            Ok(_) => return Ok((dest.to_string_lossy().to_string(), true)),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("cannot save source copy: {e}")),
        }
    }
    Err("too many files with the same source name".to_string())
}

/// Wire-compatible import progress, also usable by non-Tauri frontends.
#[derive(Debug, Clone, Serialize)]
pub struct ImportProgress {
    pub job_id: String,
    pub stage: String,
    pub current: usize,
    pub total: usize,
    pub detail: String,
    pub done: bool,
    pub error: Option<String>,
    pub report: Option<ImportReport>,
    pub custom_report: Option<Vec<CustomReport>>,
}

#[derive(Default)]
pub struct ImportCheckpoint {
    pub total: usize,
    pub report: Option<ImportReport>,
    pub custom_report: Option<Vec<CustomReport>>,
}

impl ImportCheckpoint {
    pub fn panic_event(self, job_id: &str) -> ImportProgress {
        let current = self.report.as_ref().map_or_else(
            || self.custom_report.as_ref().map_or(0, Vec::len),
            |report| report.added + report.already_there + report.failed.len(),
        );
        ImportProgress {
            job_id: job_id.to_owned(),
            stage: "complete".into(),
            current,
            total: self.total,
            detail: "Import failed unexpectedly; the current item may already be in the library"
                .into(),
            done: true,
            error: Some(
                "import worker failed unexpectedly; the current item may already be in the library"
                    .into(),
            ),
            report: self.report,
            custom_report: self.custom_report,
        }
    }
}

/// Import custom audio using a separate catalog connection and progress callback.
pub fn run_custom_job(
    job: &ImportJob,
    checkpoint: &mut ImportCheckpoint,
    emit: impl Fn(ImportProgress),
) {
    let total = job.paths.len();
    checkpoint.total = total;
    checkpoint.custom_report = Some(Vec::with_capacity(total));
    let progress =
        |stage: &str, current: usize, detail: &str, done: bool, error: Option<String>| {
            emit(ImportProgress {
                job_id: job.job_id.clone(),
                stage: stage.into(),
                current,
                total,
                detail: detail.into(),
                done,
                error,
                report: None,
                custom_report: None,
            });
        };
    if crate::cancellation::import_cancelled(&job.job_id) {
        progress("failed", 0, "", true, Some("import cancelled".into()));
        return;
    }
    let lib = match Library::open(&job.root) {
        Ok(lib) => lib,
        Err(error) => {
            progress("failed", 0, "", true, Some(error));
            return;
        }
    };
    let reports = checkpoint
        .custom_report
        .as_mut()
        .expect("initialized above");
    let mut cancellation = None;
    for (i, path) in job.paths.iter().enumerate() {
        if crate::cancellation::import_cancelled(&job.job_id) {
            cancellation = Some("import cancelled".to_string());
            break;
        }
        progress("importing audio", i, path, false, None);
        reports.push(lib.import_one_custom(path));
        progress("importing audio", i + 1, path, false, None);
    }
    let added = reports.iter().filter(|report| report.added).count();
    emit(ImportProgress {
        job_id: job.job_id.clone(),
        stage: "complete".into(),
        current: reports.len(),
        total,
        detail: format!("{added} of {total} audio file(s) imported"),
        done: true,
        error: cancellation,
        report: None,
        custom_report: Some(reports.clone()),
    });
}

/// Dispatch one queued job and publish a terminal failure on panic.
pub fn run_job(job: &ImportJob, provider: &impl TablistProvider, emit: impl Fn(ImportProgress)) {
    let mut checkpoint = ImportCheckpoint::default();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job.kind {
        ImportKind::Swf => run_container_job(job, false, &mut checkpoint, &emit),
        ImportKind::Exe => run_container_job(job, true, &mut checkpoint, &emit),
        ImportKind::Custom => run_custom_job(job, &mut checkpoint, &emit),
        ImportKind::Tablist => run_tablist_job(job, &mut checkpoint, provider, &emit),
    }));
    if result.is_err() {
        emit(checkpoint.panic_event(&job.job_id));
    }
}

pub enum ImportKind {
    Swf,
    Exe,
    Custom,
    Tablist,
}

pub struct ImportJob {
    pub root: PathBuf,
    pub kind: ImportKind,
    pub extract_audio: bool,
    pub copy_source: bool,
    pub paths: Vec<String>,
    pub cover_path: Option<String>,
    pub job_id: String,
}

pub struct ImportQueue {
    tx: SyncSender<ImportJob>,
}

const MAX_JOB_ID_BYTES: usize = 128;
const MAX_IMPORT_PATHS: usize = 10_000;
const MAX_PATH_BYTES: usize = 32_768;
const MAX_BATCH_PATH_BYTES: usize = 1024 * 1024;
const MAX_EARLY_CANCELLATIONS: usize = 32;

/// Cancel an active/queued job or record an early cancellation before enqueue.
pub fn cancel(job_id: String) -> Result<(), String> {
    if job_id.is_empty() || job_id.len() > MAX_JOB_ID_BYTES {
        return Err("invalid import job ID".into());
    }
    let mut jobs = CANCELLED_IMPORTS
        .get_or_init(Default::default)
        .lock()
        .map_err(|e| e.to_string())?;
    if let Some(cancelled) = jobs.get_mut(&job_id) {
        *cancelled = true;
    } else {
        let mut pending = EARLY_CANCELLATIONS.lock().map_err(|e| e.to_string())?;
        pending.retain(|(id, time)| {
            id != &job_id && time.elapsed() < crate::cancellation::EARLY_CANCEL_TTL
        });
        while pending.len() >= MAX_EARLY_CANCELLATIONS {
            pending.pop_front();
        }
        pending.push_back((job_id, std::time::Instant::now()));
    }
    Ok(())
}

impl ImportQueue {
    pub fn new(tx: SyncSender<ImportJob>) -> Self {
        Self { tx }
    }

    pub fn enqueue(&self, job: ImportJob) -> Result<(), String> {
        if job.job_id.is_empty()
            || job.job_id.len() > MAX_JOB_ID_BYTES
            || job.paths.is_empty()
            || job.paths.len() > MAX_IMPORT_PATHS
            || job.paths.iter().any(|path| path.len() > MAX_PATH_BYTES)
            || job.paths.iter().map(String::len).sum::<usize>() > MAX_BATCH_PATH_BYTES
            || job
                .cover_path
                .as_ref()
                .is_some_and(|path| path.len() > MAX_PATH_BYTES)
        {
            return Err("invalid import job".into());
        }
        let mut jobs = CANCELLED_IMPORTS
            .get_or_init(Default::default)
            .lock()
            .map_err(|e| e.to_string())?;
        if jobs.contains_key(&job.job_id) {
            return Err("import job ID already in use".into());
        }
        let id = job.job_id.clone();
        // Register before sending so the worker and cancel() can always find
        // an accepted job. Undo registration if the queue rejects it.
        jobs.insert(id.clone(), false);
        if let Err(error) = self.tx.try_send(job) {
            jobs.remove(&id);
            return Err(format!("import queue is busy or unavailable: {error}"));
        }
        Ok(())
    }
}

/// Clears thread-local and registered job state on return or panic.
struct JobContext<'a> {
    job_id: &'a str,
}

impl<'a> JobContext<'a> {
    fn enter(job_id: &'a str) -> Self {
        IMPORT_CONTEXT.with(|context| *context.borrow_mut() = Some(job_id.to_owned()));
        Self { job_id }
    }
}

impl Drop for JobContext<'_> {
    fn drop(&mut self) {
        import_unmark_cancelled(self.job_id);
        IMPORT_CONTEXT.with(|context| *context.borrow_mut() = None);
    }
}

/// Run a frontend-owned import batch with the same cancellation context as the
/// queue worker. The caller must use a unique ID for each batch.
pub fn with_import_context<T>(id: &str, run: impl FnOnce() -> T) -> Result<T, String> {
    if id.is_empty() || id.len() > MAX_JOB_ID_BYTES {
        return Err("invalid import job ID".into());
    }
    if IMPORT_CONTEXT.with(|context| context.borrow().is_some()) {
        return Err("nested import context".into());
    }
    {
        let mut jobs = CANCELLED_IMPORTS
            .get_or_init(Default::default)
            .lock()
            .map_err(|error| error.to_string())?;
        if jobs.contains_key(id) {
            return Err("import job ID already in use".into());
        }
        jobs.insert(id.to_owned(), false);
    }
    let _context = JobContext::enter(id);
    Ok(run())
}

/// Run queued jobs sequentially. The handler is responsible for emitting a
/// terminal event and recovering per-job panics; context cleanup is automatic.
pub fn worker_loop(rx: Receiver<ImportJob>, mut run: impl FnMut(&ImportJob)) {
    for job in rx {
        let _context = JobContext::enter(&job.job_id);
        run(&job);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cancellation::import_cancelled;

    #[test]
    fn frontend_batch_cancellation_uses_context_and_cleans_up() {
        let id = "frontend-batch-cancellation-test";
        with_import_context(id, || {
            assert!(crate::cancellation::check_cancelled().is_ok());
            cancel(id.to_owned()).unwrap();
            assert!(crate::cancellation::check_cancelled().is_err());
            assert!(with_import_context("nested", || ()).is_err());
        })
        .unwrap();
        assert!(crate::cancellation::check_cancelled().is_ok());
        assert!(!import_cancelled(id));
    }

    #[test]
    fn frontend_batch_cancellation_keeps_committed_audio_and_partial_report() {
        let directory = tempfile::tempdir().unwrap();
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36u32 + 1600).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&1600u32.to_le_bytes());
        wav.extend_from_slice(&[0; 1600]);
        let first = directory.path().join("first.wav");
        let second = directory.path().join("second.wav");
        std::fs::write(&first, &wav).unwrap();
        std::fs::write(&second, &wav).unwrap();
        let mut job = job("frontend-partial-cancellation");
        job.root = directory.path().join("library");
        job.kind = ImportKind::Custom;
        job.paths = vec![
            first.to_string_lossy().into_owned(),
            second.to_string_lossy().into_owned(),
        ];
        let events = std::cell::RefCell::new(Vec::new());
        with_import_context(&job.job_id, || {
            run_custom_job(&job, &mut ImportCheckpoint::default(), |event| {
                if event.current == 1 && !event.done {
                    cancel(job.job_id.clone()).unwrap();
                }
                events.borrow_mut().push(event);
            });
        })
        .unwrap();
        let events = events.into_inner();
        let terminal = events.last().unwrap();
        assert_eq!(terminal.error.as_deref(), Some("import cancelled"));
        assert_eq!(terminal.custom_report.as_ref().unwrap().len(), 1);
        assert!(terminal.custom_report.as_ref().unwrap()[0].added);
        assert_eq!(
            Library::open(&job.root)
                .unwrap()
                .list_tracks()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(std::fs::read(first).unwrap(), wav);
        assert_eq!(std::fs::read(second).unwrap(), wav);
    }

    #[test]
    fn dispatcher_reports_provider_panic_as_terminal_event() {
        struct Panics;
        impl TablistProvider for Panics {
            fn resolve(&self, _: &str) -> Result<TablistPage, String> {
                panic!("provider failed")
            }
            fn cover(&self, _: &str, _: &str) -> Result<Vec<u8>, String> {
                unreachable!()
            }
            fn track(&self, _: &TablistTrack, _: &str) -> Result<Vec<u8>, String> {
                unreachable!()
            }
        }
        let mut job = job("provider-panic-test");
        job.kind = ImportKind::Tablist;
        let events = std::cell::RefCell::new(Vec::new());
        run_job(&job, &Panics, |event| events.borrow_mut().push(event));
        let events = events.into_inner();
        let terminal = events.last().unwrap();
        assert!(terminal.done);
        assert!(terminal.error.as_deref().unwrap().contains("unexpectedly"));
    }

    #[test]
    fn container_worker_imports_swf_and_projector_without_frontend() {
        let temp = tempfile::tempdir().unwrap();
        let mut tag = crate::import::fixture::define_sound_tag(
            23,
            crate::import::swf::FORMAT_ADPCM,
            &[0, 0, 0, 0],
        );
        tag[5..9].copy_from_slice(&2u32.to_le_bytes());
        let swf = crate::import::fixture::fws_file(10, &tag);
        for exe in [false, true] {
            let mut data = if exe {
                [b"MZ".as_slice(), &[0; 512]].concat()
            } else {
                Vec::new()
            };
            data.extend_from_slice(&swf);
            let source = temp
                .path()
                .join(if exe { "source.exe" } else { "source.swf" });
            std::fs::write(&source, &data).unwrap();
            let root = temp.path().join(if exe { "exe-lib" } else { "swf-lib" });
            let mut job = job(if exe {
                "container-exe-test"
            } else {
                "container-swf-test"
            });
            job.root = root.clone();
            job.paths = vec![source.to_string_lossy().into_owned()];
            job.copy_source = true;
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let queue = ImportQueue::new(tx);
            queue.enqueue(job).unwrap();
            drop(queue);
            let events = std::cell::RefCell::new(Vec::new());
            worker_loop(rx, |job| {
                run_container_job(job, exe, &mut ImportCheckpoint::default(), |event| {
                    events.borrow_mut().push(event);
                })
            });
            let events = events.into_inner();
            let terminal = events.last().unwrap();
            assert!(
                terminal.done && terminal.error.is_none(),
                "{:?}",
                terminal.error
            );
            let report = terminal.report.as_ref().unwrap();
            assert_eq!(report.added, 1, "{:?}", report.failed);
            let lib = Library::open(&root).unwrap();
            let track = lib.get_track(report.track_ids[0]).unwrap().unwrap();
            assert!(track.source_managed);
            assert_eq!(track.audio_storage, "embedded");
            assert!(!lib
                .playback_request(track.id)
                .unwrap()
                .decode()
                .unwrap()
                .samples
                .is_empty());
            assert_eq!(std::fs::read(&source).unwrap(), data);
            assert_eq!(std::fs::read(&track.file_path).unwrap(), data);
        }
    }

    #[test]
    fn tablist_worker_uses_provider_and_reports_partial_download_errors() {
        struct Provider;
        impl TablistProvider for Provider {
            fn resolve(&self, _: &str) -> Result<TablistPage, String> {
                Ok(TablistPage {
                    title: "Test".into(),
                    path: "looper/test".into(),
                    cover_path: None,
                    tracks: vec![
                        TablistTrack {
                            id: "1".into(),
                            title: "missing".into(),
                            path: "one".into(),
                            bpm: None,
                            extension: "wav".into(),
                        },
                        TablistTrack {
                            id: "2".into(),
                            title: "also missing".into(),
                            path: "two".into(),
                            bpm: Some(120.0),
                            extension: "wav".into(),
                        },
                    ],
                })
            }
            fn cover(&self, _: &str, _: &str) -> Result<Vec<u8>, String> {
                unreachable!()
            }
            fn track(&self, track: &TablistTrack, referrer: &str) -> Result<Vec<u8>, String> {
                assert_eq!(referrer, "https://tablist.net/looper/test");
                if track.id == "1" {
                    return Err("download failed".into());
                }
                let mut wav = b"RIFF".to_vec();
                wav.extend_from_slice(&(36u32 + 1600).to_le_bytes());
                wav.extend_from_slice(b"WAVEfmt ");
                wav.extend_from_slice(&16u32.to_le_bytes());
                wav.extend_from_slice(&1u16.to_le_bytes());
                wav.extend_from_slice(&1u16.to_le_bytes());
                wav.extend_from_slice(&8000u32.to_le_bytes());
                wav.extend_from_slice(&16000u32.to_le_bytes());
                wav.extend_from_slice(&2u16.to_le_bytes());
                wav.extend_from_slice(&16u16.to_le_bytes());
                wav.extend_from_slice(b"data");
                wav.extend_from_slice(&1600u32.to_le_bytes());
                wav.extend_from_slice(&[0; 1600]);
                Ok(wav)
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let mut job = job("tablist-provider-test");
        job.root = temp.path().join("library");
        job.kind = ImportKind::Tablist;
        job.paths = vec!["https://tablist.net/looper/test".into()];
        let events = std::cell::RefCell::new(Vec::new());
        run_tablist_job(&job, &mut ImportCheckpoint::default(), &Provider, |event| {
            events.borrow_mut().push(event)
        });
        let events = events.into_inner();
        let terminal = events.last().unwrap();
        assert!(terminal.done && terminal.error.is_none());
        assert_eq!(terminal.current, 2);
        let reports = terminal.custom_report.as_ref().unwrap();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].error.as_deref(), Some("download failed"));
        assert!(reports[1].added, "{:?}", reports[1].error);
        assert!(Library::open(&job.root)
            .unwrap()
            .get_track(reports[1].track_id.unwrap())
            .unwrap()
            .is_some());
        assert_eq!(serde_json::to_value(terminal).unwrap()["stage"], "complete");
    }

    fn job(id: &str) -> ImportJob {
        ImportJob {
            root: PathBuf::new(),
            kind: ImportKind::Swf,
            extract_audio: false,
            copy_source: false,
            paths: vec!["input.swf".into()],
            cover_path: None,
            job_id: id.into(),
        }
    }

    #[test]
    fn queue_is_bounded_and_rejects_duplicate_ids() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let queue = ImportQueue::new(tx);
        queue.enqueue(job("core-queue-1")).unwrap();
        assert!(queue.enqueue(job("core-queue-1")).is_err());
        assert!(queue.enqueue(job("core-queue-2")).is_err());
        rx.recv().unwrap();
        import_unmark_cancelled("core-queue-1");
        queue.enqueue(job("core-queue-2")).unwrap();
        rx.recv().unwrap();
        import_unmark_cancelled("core-queue-2");
    }

    #[test]
    fn worker_sets_context_and_cleans_up_without_frontend() {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let queue = ImportQueue::new(tx);
        queue.enqueue(job("core-worker-1")).unwrap();
        drop(queue);
        worker_loop(rx, |job| {
            assert_eq!(job.job_id, "core-worker-1");
            IMPORT_CONTEXT.with(|context| {
                assert_eq!(context.borrow().as_deref(), Some("core-worker-1"));
            });
        });
        assert!(!import_cancelled("core-worker-1"));
        assert!(!CANCELLED_IMPORTS
            .get()
            .unwrap()
            .lock()
            .unwrap()
            .contains_key("core-worker-1"));
        IMPORT_CONTEXT.with(|context| assert!(context.borrow().is_none()));
    }

    #[test]
    fn custom_worker_reports_partial_results_after_cancellation() {
        let directory = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let queue = ImportQueue::new(tx);
        let mut job = job("core-custom-cancel");
        job.root = directory.path().join("library");
        job.kind = ImportKind::Custom;
        job.paths = vec!["missing-one.wav".into(), "missing-two.wav".into()];
        queue.enqueue(job).unwrap();
        drop(queue);
        let events = std::cell::RefCell::new(Vec::new());
        worker_loop(rx, |job| {
            run_custom_job(job, &mut ImportCheckpoint::default(), |event| {
                if event.current == 1 && !event.done {
                    cancel(job.job_id.clone()).unwrap();
                }
                events.borrow_mut().push(event);
            });
        });
        let events = events.into_inner();
        let terminal = events.last().unwrap();
        assert!(terminal.done);
        assert_eq!(terminal.error.as_deref(), Some("import cancelled"));
        assert_eq!(terminal.current, 1);
        assert_eq!(terminal.total, 2);
        assert_eq!(terminal.custom_report.as_ref().unwrap().len(), 1);
        let json = serde_json::to_value(terminal).unwrap();
        assert_eq!(json["stage"], "complete");
        assert_eq!(json["custom_report"].as_array().unwrap().len(), 1);
        assert!(json["report"].is_null());
    }
}
