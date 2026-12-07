use std::process::Command;

#[test]
fn malformed_headless_requests_return_a_structured_error() {
    let exe = env!("CARGO_BIN_EXE_olooper-tablist-wry");
    for args in [
        vec!["--slint-tablist", "cover"],
        vec![
            "--slint-tablist",
            "track",
            "not-json",
            "https://tablist.net/",
        ],
        vec!["--slint-tablist", "unsupported"],
    ] {
        let output = Command::new(exe).args(args).output().unwrap();
        assert!(!output.status.success());
        let output = String::from_utf8(output.stdout).unwrap();
        let json = output
            .strip_prefix("olooper-tablist ")
            .expect("structured helper response");
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        assert!(value["error"].as_str().is_some_and(|s| !s.is_empty()));
    }
}
