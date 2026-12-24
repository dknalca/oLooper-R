//! Requires the verified local Eighth Wave fixture; writes only to a temp library.
use olooper_core::{import, library};

#[test]
#[ignore = "requires OLOOPER_TEMPO_SWF pointing to the verified Eighth Wave"]
fn verified_tempos_survive_import_and_reanalysis() {
    let path = std::env::var("OLOOPER_TEMPO_SWF").unwrap();
    let hash = "ab23c8c94d1ac7a2bc7f931a645bcfa5499ba3c100ee2ec99fe0a0a205996fd3";
    let expected = [61., 65., 65., 66.7, 70., 70., 70., 71., 71., 73., 77.];
    let sounds = import::swf::parse(&std::fs::read(&path).unwrap())
        .unwrap()
        .sounds;
    for reverse in [false, true] {
        let mut selected = sounds[..expected.len()].to_vec();
        if reverse {
            selected.reverse();
        }
        let root = tempfile::tempdir().unwrap();
        let library = library::Library::open(root.path()).unwrap();
        let report = library
            .import_embedded_sounds_with_cover_and_progress(
                "Tempo verification",
                "swf",
                &path,
                hash,
                false,
                None,
                None,
                &selected,
                None,
                |_, _, _| Ok(()),
            )
            .map_err(|(_, message)| message)
            .unwrap();
        assert_eq!(report.track_ids.len(), expected.len());
        for (index, id) in report.track_ids.iter().enumerate() {
            let bpm = expected[if reverse {
                expected.len() - 1 - index
            } else {
                index
            }];
            assert_eq!(library.get_track(*id).unwrap().unwrap().bpm, Some(bpm));
            assert!(matches!(
                library.reanalyze_bpm_track(*id).unwrap(),
                library::BpmOutcome::Updated(_)
            ));
            assert_eq!(library.get_track(*id).unwrap().unwrap().bpm, Some(bpm));
        }
    }
}
