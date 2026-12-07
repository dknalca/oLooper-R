//! Worker-level integration without Tauri, a webview, or an audio device.
use olooper_core::bpm_jobs::BpmJobs;
use olooper_core::import_jobs::{
    run_custom_job, worker_loop, ImportCheckpoint, ImportJob, ImportKind, ImportQueue,
};
use olooper_core::library::Library;
use std::time::Duration;

#[test]
fn import_audio_then_reanalyse_catalog_via_worker_callbacks() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("catalog");
    let source = temp.path().join("source.wav");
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
    for sample in 0..800i16 {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(&source, &wav).unwrap();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let queue = ImportQueue::new(tx);
    queue
        .enqueue(ImportJob {
            root: root.clone(),
            kind: ImportKind::Custom,
            extract_audio: true,
            copy_source: false,
            paths: vec![source.to_string_lossy().into_owned()],
            cover_path: None,
            job_id: "integration-import".into(),
        })
        .unwrap();
    drop(queue);
    let (events_tx, events_rx) = std::sync::mpsc::channel();
    worker_loop(rx, |job| {
        run_custom_job(job, &mut ImportCheckpoint::default(), |event| {
            events_tx.send(event).unwrap();
        });
    });
    let events: Vec<_> = events_rx.try_iter().collect();
    let terminal = events.last().unwrap();
    assert!(terminal.done);
    assert!(terminal.error.is_none());
    let report = &terminal.custom_report.as_ref().unwrap()[0];
    assert!(report.added, "{:?}", report.error);
    let id = report.track_id.unwrap();
    let library = Library::open(&root).unwrap();
    library.update_bpm(id, 120.0, None, true).unwrap();
    drop(library);
    let jobs = BpmJobs::default();
    let (tx, rx) = std::sync::mpsc::channel();
    jobs.start_catalog(
        root.clone(),
        vec![id],
        "integration-bpm".into(),
        move |event| {
            if event.done() {
                tx.send(event.clone()).unwrap();
            }
        },
    )
    .unwrap();
    let result = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(result.state, "completed");
    assert_eq!(result.report.processed, 1);
    assert_eq!(result.report.protected, 1);
    assert_eq!(
        Library::open(&root)
            .unwrap()
            .get_track(id)
            .unwrap()
            .unwrap()
            .bpm,
        Some(120.0)
    );
    assert_eq!(std::fs::read(source).unwrap(), wav);
}
