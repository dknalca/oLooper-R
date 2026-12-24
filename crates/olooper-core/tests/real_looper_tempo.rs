use olooper_core::{analysis, embedded, import};

#[test]
#[ignore = "requires OLOOPER_TEMPO_SWF and OLOOPER_TEMPO_HASH"]
fn compare_imported_tempos() {
    let path = std::env::var("OLOOPER_TEMPO_SWF").unwrap();
    let hash = std::env::var("OLOOPER_TEMPO_HASH").unwrap();
    let sounds = import::swf::parse(&std::fs::read(&path).unwrap())
        .unwrap()
        .sounds;
    let root = tempfile::tempdir().unwrap();
    let library = olooper_core::library::Library::open(root.path()).unwrap();
    let report = library
        .import_embedded_sounds_with_cover_and_progress(
            "Tempo diagnostic",
            "swf",
            &path,
            &hash,
            false,
            None,
            None,
            &sounds,
            None,
            |_, _, _| Ok(()),
        )
        .map_err(|(_, message)| message)
        .unwrap();
    assert_eq!(report.track_ids.len(), sounds.len());
    for (index, id) in report.track_ids.iter().enumerate() {
        let track = library.get_track(*id).unwrap().unwrap();
        let sound = track.source_sound_id;
        let buf = embedded::decode_embedded_sound_file(&path, "swf", sound as u16, &hash).unwrap();
        let raw =
            analysis::estimate_with_context(&buf, analysis::TempoContext::PerfectLoop4_4).unwrap();
        let imported = track.bpm.unwrap();
        assert_eq!(imported, raw.bpm, "import changed sound {sound}'s BPM");
        let bars = imported * buf.frames() as f64 / (240.0 * buf.rate as f64);
        println!(
            "{:02} {sound} {:.1} {:.2} {imported:.1} {bars:.2}",
            index + 1,
            raw.bpm,
            raw.confidence
        );
    }
}

#[test]
#[ignore = "requires OLOOPER_TEMPO_SWF pointing to The Eighth Wave Looper - REDUX"]
fn user_checked_tempos() {
    const HASH: &str = "ab23c8c94d1ac7a2bc7f931a645bcfa5499ba3c100ee2ec99fe0a0a205996fd3";
    let expected = [61., 65., 65., 66.7, 70., 70., 70., 71., 71., 73., 77.];
    let path = std::env::var("OLOOPER_TEMPO_SWF").unwrap();
    let sounds = import::swf::parse(&std::fs::read(&path).unwrap())
        .unwrap()
        .sounds;
    let mut actual = Vec::new();
    for sound in sounds.iter().take(expected.len()) {
        let buf = embedded::decode_embedded_sound_file(&path, "swf", sound.id, HASH).unwrap();
        let result =
            analysis::estimate_with_context(&buf, analysis::TempoContext::PerfectLoop4_4).unwrap();
        println!(
            "{}: {:.2}s {result:?}",
            sound.id,
            buf.frames() as f64 / buf.rate as f64
        );
        actual.push(result.bpm);
    }
    assert_eq!(actual, expected);
}
