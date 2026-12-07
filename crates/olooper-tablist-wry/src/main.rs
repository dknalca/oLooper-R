use std::{ffi::OsStr, io::Write};

mod tablist;
mod webview;

fn send(value: serde_json::Value) {
    let _ = writeln!(std::io::stdout().lock(), "olooper-tablist {value}");
}

fn download(args: &[String]) -> Option<Result<Vec<u8>, String>> {
    match args {
        [action, path, referrer] if action == "cover" => {
            Some(tablist::download_cover(path, referrer))
        }
        [action, track, referrer] if action == "track" => Some(
            serde_json::from_str::<tablist::TablistTrack>(track)
                .map_err(|error| error.to_string())
                .and_then(|track| tablist::download_track(&track, referrer)),
        ),
        [action, ..] if action == "cover" || action == "track" => {
            Some(Err("Invalid Tablist download request".into()))
        }
        _ => None,
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = if args.first().map(String::as_str) == Some("--slint-tablist") {
        &args[1..]
    } else {
        &args[..]
    };
    if let Some(result) = download(args) {
        let result = result.and_then(|bytes| {
            let mut out = std::io::stdout().lock();
            writeln!(out, "olooper-tablist-binary {}", bytes.len())
                .and_then(|_| out.write_all(&bytes))
                .and_then(|_| out.flush())
                .map_err(|error| error.to_string())
        });
        if let Err(error) = result {
            send(serde_json::json!({ "error": error }));
            std::process::exit(1);
        }
        return;
    }
    let action = args.first().map(String::as_str);
    if !matches!(action, Some("search" | "resolve")) {
        send(serde_json::json!({ "error": "Invalid Tablist helper request" }));
        std::process::exit(1);
    }
    let args = args.to_vec();
    if let Err(error) = webview::run(move |browser| match args.as_slice() {
        [action, query, offset] if OsStr::new(action) == "search" => {
            let offset = offset.parse().map_err(|_| "Invalid catalog offset")?;
            let page = tablist::search_loopers(&browser, query, offset)?;
            send(serde_json::json!({ "page": page }));
            Ok(())
        }
        [action, url] if OsStr::new(action) == "resolve" => {
            let page = tablist::resolve_page(url, &browser)?;
            send(serde_json::json!({ "resolved": page }));
            Ok(())
        }
        _ => Err("Invalid Tablist helper request".into()),
    }) {
        send(serde_json::json!({ "error": error }));
        std::process::exit(1);
    }
}
