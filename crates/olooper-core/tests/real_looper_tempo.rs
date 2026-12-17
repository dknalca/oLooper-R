//! Optional, read-only diagnostic; samples remain outside the repository.
#[test]
#[ignore = "requires a user-supplied SWF and its catalog SHA-256"]
fn inspect_embedded_tempo() {
    let path = std::env::var("OLOOPER_TEMPO_SWF").expect("OLOOPER_TEMPO_SWF");
    let hash = std::env::var("OLOOPER_TEMPO_HASH").expect("OLOOPER_TEMPO_HASH");
    let ids = std::env::var("OLOOPER_TEMPO_IDS").expect("OLOOPER_TEMPO_IDS");
    for id in ids.split(',') {
        let id: u16 = id.parse().unwrap();
        let buffer = olooper_core::embedded::decode_embedded_sound_file(&path, "swf", id, &hash)
            .expect("decode embedded sound");
        let result = olooper_core::analysis::estimate_with_context(
            &buffer,
            olooper_core::analysis::TempoContext::PerfectLoop4_4,
        );
        println!("sound {id}: {result:?}");
    }
}
