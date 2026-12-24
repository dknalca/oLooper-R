use olooper_core::{embedded, import, library};

#[test]
#[ignore = "requires OLOOPER_COLLECTABLE_EXE"]
fn empty_stream_is_ignored_and_sound_68_decodes_under_sixteen_minutes() {
    let path = std::env::var("OLOOPER_COLLECTABLE_EXE").unwrap();
    let data = std::fs::read(&path).unwrap();
    let hash = library::sha256_hex(&data);
    let collection = import::exe::extract(&data).unwrap();
    assert!(!collection.skipped.iter().any(|issue| issue.id == 32768));
    assert!(!collection.sounds.iter().any(|sound| sound.id == 32768));
    drop((data, collection));
    let buffer = embedded::decode_embedded_sound_file(&path, "exe", 68, &hash).unwrap();
    let duration = buffer.duration_ms();
    println!("Sound 68: {duration} ms");
    assert!((957_000..=960_000).contains(&duration));
}
