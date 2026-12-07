//! Public playback API usable without Tauri or an audio device.
use olooper_core::player::{self, AudioLoadRequest, LoopRegion};
use std::sync::{atomic::AtomicUsize, Arc};

#[test]
fn decode_and_loop_a_file_and_start_a_headless_engine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("loop.wav");
    let samples = [100i16, -100, 200, -200];
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(36u32 + samples.len() as u32 * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&44100u32.to_le_bytes());
    wav.extend_from_slice(&88200u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(samples.len() as u32 * 2).to_le_bytes());
    for sample in samples {
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(&path, wav).unwrap();
    let path = path.to_str().unwrap().to_owned();
    let request = AudioLoadRequest::file(path.clone(), path).with_practice(1, 3, true);
    let buffer = request.decode().unwrap();
    assert_eq!(request.region(&buffer), (1, 3, true));
    let looped: Vec<i16> = LoopRegion::new(
        Arc::new(buffer),
        1,
        1,
        3,
        true,
        Arc::new(AtomicUsize::new(0)),
    )
    .take(4)
    .collect();
    assert_eq!(looped, [-100, 200, -100, 200]);
    let engine = player::spawn();
    assert!(!engine.status().unwrap().loaded);
    assert!(!engine.unload().unwrap().loaded);
}
