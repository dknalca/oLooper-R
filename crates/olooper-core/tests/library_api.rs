//! Catalog and playback integration through the public Rust API.
use olooper_core::library::Library;

#[test]
fn import_reopen_and_decode_without_tauri_or_audio_device() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.wav");
    let root = temp.path().join("catalog");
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
    let library = Library::open(&root).unwrap();
    let report = library.import_one_custom(source.to_str().unwrap());
    assert!(report.added, "{:?}", report.error);
    let id = report.track_id.unwrap();
    drop(library);
    let library = Library::open(&root).unwrap();
    assert!(library.get_track(id).unwrap().is_some());
    let request = library.playback_request(id).unwrap();
    assert_eq!(request.decode().unwrap().frames(), 800);
    assert_eq!(std::fs::read(source).unwrap(), wav);
}
