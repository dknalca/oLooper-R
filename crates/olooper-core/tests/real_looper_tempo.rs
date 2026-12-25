//! Optional, read-only diagnostic; samples remain outside the repository.
#[test]
#[ignore = "requires a user-supplied SWF and its catalog SHA-256"]
fn inspect_embedded_tempo() {
    let path = std::env::var("OLOOPER_TEMPO_SWF").expect("OLOOPER_TEMPO_SWF");
    let hash = std::env::var("OLOOPER_TEMPO_HASH").expect("OLOOPER_TEMPO_HASH");
    let ids = std::env::var("OLOOPER_TEMPO_IDS").expect("OLOOPER_TEMPO_IDS");
    let all_sounds = if ids == "all" {
        // Enumerate actual sound tags, then verify the source hash before
        // decoding/analyzing rather than assuming character-ID spacing.
        let sounds = olooper_core::import::swf::parse(&std::fs::read(&path).expect("read SWF"))
            .expect("parse SWF")
            .sounds;
        let Some(first) = sounds.first() else {
            panic!("SWF contains no sounds");
        };
        let _verified =
            olooper_core::embedded::decode_embedded_sound_file(&path, "swf", first.id, &hash)
                .expect("verify/decode first sound");
        Some(sounds)
    } else {
        None
    };
    let ids: Vec<u16> = all_sounds.as_ref().map_or_else(
        || ids.split(',').map(|id| id.parse().unwrap()).collect(),
        |sounds| sounds.iter().map(|sound| sound.id).collect(),
    );
    for (index, id) in ids.into_iter().enumerate() {
        let buffer = olooper_core::embedded::decode_embedded_sound_file(&path, "swf", id, &hash)
            .expect("decode embedded sound");
        let result = olooper_core::analysis::estimate_with_context(
            &buffer,
            olooper_core::analysis::TempoContext::PerfectLoop4_4,
        );
        println!("track {:02}, sound {id}: {result:?}", index + 1);
    }
    if let Some(sounds) = all_sounds {
        // Run the real importer in a disposable library as well, so sequence
        // refinement and source-backed playback follow the application path.
        let root = tempfile::tempdir().expect("temporary library root");
        let library = olooper_core::library::Library::open(root.path()).expect("open temp library");
        let report = library
            .import_embedded_sounds_with_cover_and_progress(
                "Sixth Wave diagnostic",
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
            .expect("import into temporary library");
        for (index, id) in report.track_ids.iter().enumerate() {
            let track = library
                .get_track(*id)
                .expect("get track")
                .expect("track exists");
            println!(
                "imported {:02}, sound {}: {:.1} BPM ({})",
                index + 1,
                track.source_sound_id,
                track.bpm.unwrap_or_default(),
                track.bpm_source.as_deref().unwrap_or("unknown")
            );
        }
    }
}

/// User-checked tempos for the first tracks of one SWF, in import order.
/// This is a measurement, not an assertion that the current detector is right.
#[test]
#[ignore = "requires the user-supplied Eighth Wave SWF"]
fn measure_user_checked_tempos() {
    const HASH: &str = "ab23c8c94d1ac7a2bc7f931a645bcfa5499ba3c100ee2ec99fe0a0a205996fd3";
    const REFERENCE: [f64; 11] = [
        61.0, 65.0, 65.0, 66.7, 70.0, 70.0, 70.0, 71.0, 71.0, 73.0, 77.0,
    ];
    let path = std::env::var("OLOOPER_TEMPO_SWF").expect("OLOOPER_TEMPO_SWF");
    // Validate the file hash before using the import order as a reference.
    let first = olooper_core::embedded::decode_embedded_sound_file(&path, "swf", 6, HASH)
        .expect("matching reference SWF");
    drop(first);
    let bytes = std::fs::read(&path).expect("read reference SWF");
    let sounds = olooper_core::import::swf::parse(&bytes).expect("parse reference SWF");
    drop(bytes);
    let root = tempfile::tempdir().unwrap();
    let library = olooper_core::library::Library::open(root.path()).unwrap();
    let report = library
        .import_embedded_sounds_with_cover_and_progress(
            "Calibration",
            "swf",
            &path,
            HASH,
            false,
            None,
            None,
            &sounds.sounds,
            None,
            |_, _, _| Ok(()),
        )
        .map_err(|(_, message)| message)
        .unwrap();
    assert_eq!(report.track_ids.len(), 52);
    let mut exact = 0;
    let mut octave = 0;
    for (index, &id) in report.track_ids.iter().enumerate() {
        let track = library.get_track(id).unwrap().unwrap();
        let bpm = track.bpm.unwrap();
        println!("{:02} id={} {:.1}", index + 1, track.source_sound_id, bpm);
        if index == 29 {
            assert!(
                (bpm - 119.0).abs() <= 0.2,
                "track 30 should not collapse below track 29"
            );
        }
        if index == 30 {
            assert!(
                bpm >= library
                    .get_track(report.track_ids[29])
                    .unwrap()
                    .unwrap()
                    .bpm
                    .unwrap(),
                "track 31 should be at least as fast as track 30"
            );
        }
        if index == 31 {
            assert!(
                (bpm - 130.0).abs() <= 0.2,
                "track 32 octave should follow established source trend"
            );
        }
        if index == 29 {
            assert_eq!(bpm, 119.0);
            assert_eq!(library.analyze_bpm(id).unwrap().bpm, Some(bpm));
        }
        let Some(&reference) = REFERENCE.get(index) else {
            continue;
        };
        let matches = (bpm - reference).abs() <= 0.15;
        let double = (bpm / 2.0 - reference).abs() <= 0.15;
        exact += usize::from(matches);
        octave += usize::from(double);
    }
    println!(
        "matches: {exact}/{}; double: {octave}/{}",
        REFERENCE.len(),
        REFERENCE.len()
    );
    assert_eq!(exact, REFERENCE.len());
}
