use crate::TablistRow;
use olooper_core::import_jobs::{TablistPage, TablistProvider, TablistTrack};
use rand::Rng;
use serde_json::Value;
use std::{
    collections::HashMap,
    ffi::OsStr,
    io::{BufRead, BufReader, Read},
    path::PathBuf,
    process::{Command, Stdio},
};

const MAX_HELPER_LINE: u64 = 8 * 1024 * 1024;
const MAX_RANDOM_PAGES: usize = 100;

fn read_helper_line(reader: &mut impl BufRead, line: &mut String) -> Result<bool, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_HELPER_LINE + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_HELPER_LINE {
        return Err("Respuesta del auxiliar de Tablist demasiado grande".into());
    }
    if bytes.is_empty() {
        return Ok(false);
    }
    *line = String::from_utf8(bytes)
        .map_err(|_| "Respuesta del auxiliar de Tablist no es UTF-8".to_string())?;
    Ok(true)
}

fn helper_path() -> Result<PathBuf, String> {
    #[cfg(test)]
    if let Some(path) = std::env::var_os("OLOOPER_TABLIST_TEST_HELPER") {
        return Ok(path.into());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let name = if cfg!(windows) {
        "oLooper-Tablist.exe"
    } else {
        "oLooper-Tablist"
    };
    Ok(exe.with_file_name(name))
}

fn call(args: &[&OsStr], mut consume: impl FnMut(Value)) -> Result<(), String> {
    let mut command = Command::new(helper_path()?);
    command
        .arg("--slint-tablist")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Keep the command-line helper's piped protocol without flashing a console.
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("No se pudo iniciar el auxiliar de Tablist: {error}"))?;

    let mut error = None;
    let stdout = child.stdout.take().expect("piped helper output");
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        match read_helper_line(&mut reader, &mut line) {
            Ok(true) => {}
            Ok(false) => break,
            Err(err) => {
                error = Some(err);
                break;
            }
        }
        let Some(json) = line.strip_prefix("olooper-tablist ") else {
            continue;
        };
        match serde_json::from_str::<Value>(json) {
            Ok(value) => {
                if let Some(message) = value["error"].as_str() {
                    error = Some(message.to_owned());
                } else {
                    consume(value);
                }
            }
            Err(err) => error = Some(format!("Respuesta inválida de Tablist: {err}")),
        }
    }
    if error.is_some() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    if let Some(error) = error {
        return Err(error);
    }
    if !status.success() {
        return Err(format!("El auxiliar de Tablist terminó con {status}"));
    }
    Ok(())
}

pub fn search(query: &str, offset: usize) -> Result<(usize, Vec<TablistRow>), String> {
    let mut page = None;
    call(
        &[
            OsStr::new("search"),
            OsStr::new(query),
            OsStr::new(&offset.to_string()),
        ],
        |value| {
            if let Some(result) = value.get("page") {
                page = Some(result.clone());
            }
        },
    )?;
    let page = page.ok_or("Tablist no devolvió resultados")?;
    parse_page(&page)
}

fn parse_page(page: &Value) -> Result<(usize, Vec<TablistRow>), String> {
    let hits = page["hits"].as_array().ok_or("Catálogo Tablist inválido")?;
    let rows = hits
        .iter()
        .filter_map(|hit| {
            let title = hit["title"].as_str()?;
            let path = hit["path"].as_str()?;
            Some(TablistRow {
                title: title.into(),
                url: format!("https://tablist.net/{path}").into(),
                path: path.into(),
                tags: hit["tags"]
                    .as_array()
                    .map(|tags| {
                        tags.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" · ")
                    })
                    .filter(|tags| !tags.is_empty())
                    .unwrap_or_else(|| "—".into())
                    .into(),
                loops: hit["loops"]
                    .as_array()
                    .map_or(0, Vec::len)
                    .to_string()
                    .into(),
                date: hit["date"]
                    .as_str()
                    .filter(|date| !date.is_empty())
                    .unwrap_or("—")
                    .into(),
                downloaded: false,
            })
        })
        .collect();
    let total = page["estimatedTotalHits"].as_u64().unwrap_or_default() as usize;
    Ok((total, rows))
}

pub fn route_key(value: &str) -> &str {
    let path = value
        .strip_prefix("https://tablist.net/")
        .or_else(|| value.strip_prefix("https://www.tablist.net/"))
        .unwrap_or(value);
    path.split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_matches('/')
}

fn pick_random(
    sources: &[String],
    mut search_page: impl FnMut(usize) -> Result<(usize, Vec<TablistRow>), String>,
    mut draw: impl FnMut(usize) -> usize,
    mut check: impl FnMut() -> Result<(), String>,
) -> Result<TablistRow, String> {
    let mut counts = HashMap::new();
    for source in sources {
        *counts.entry(route_key(source)).or_insert(0usize) += 1;
    }
    check()?;
    let (total, first) = search_page(0)?;
    if total == 0 {
        return Err("El catálogo de Tablist está vacío.".into());
    }
    let pages = total.div_ceil(24);
    let start = draw(pages);
    for distance in 0..pages.min(MAX_RANDOM_PAGES) {
        check()?;
        let page = if distance >= pages - start {
            distance - (pages - start)
        } else {
            start + distance
        };
        let rows = if page == 0 {
            first.clone()
        } else {
            search_page(page * 24)?.1
        };
        let candidates: Vec<_> = rows
            .into_iter()
            .filter(|row| {
                let loops = row.loops.parse::<usize>().unwrap_or(0);
                loops == 0 || counts.get(route_key(&row.path)).copied().unwrap_or(0) < loops
            })
            .collect();
        if !candidates.is_empty() {
            return Ok(candidates[draw(candidates.len())].clone());
        }
    }
    if pages > MAX_RANDOM_PAGES {
        Err(
            "No se encontró un looper sin descargar en las primeras 100 páginas consultadas."
                .into(),
        )
    } else {
        Err("Todos los loopers disponibles ya están descargados.".into())
    }
}

pub fn random_looper(sources: &[String]) -> Result<TablistRow, String> {
    pick_random(
        sources,
        |offset| search("", offset),
        |count| rand::rng().random_range(0..count),
        olooper_core::cancellation::check_cancelled,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_rows_preserve_metadata_and_fallbacks() {
        let page = serde_json::json!({"estimatedTotalHits": 2, "hits": [
            {"title":"Primer looper", "path":"looper/uno", "tags":["DJ", "scratch"],
             "loops":["a", "b"], "date":"2025-01-02"},
            {"title":"Sin datos", "path":"looper/dos"}
        ]});
        let (total, rows) = parse_page(&page).unwrap();
        assert_eq!(total, 2);
        assert_eq!(rows[0].tags.as_str(), "DJ · scratch");
        assert_eq!(rows[0].loops.as_str(), "2");
        assert_eq!(rows[0].date.as_str(), "2025-01-02");
        assert_eq!(rows[0].url.as_str(), "https://tablist.net/looper/uno");
        assert_eq!(rows[1].tags.as_str(), "—");
        assert_eq!(rows[1].loops.as_str(), "0");
    }

    #[test]
    fn random_search_wraps_pages_and_skips_downloaded_loopers() {
        let row = |name: &str, loops: &str| TablistRow {
            title: name.into(),
            path: format!("looper/{name}").into(),
            url: format!("https://tablist.net/looper/{name}").into(),
            loops: loops.into(),
            ..Default::default()
        };
        let sources = vec!["https://tablist.net/looper/done".into()];
        let mut offsets = Vec::new();
        let chosen = pick_random(
            &sources,
            |offset| {
                offsets.push(offset);
                Ok((
                    25,
                    if offset == 0 {
                        vec![row("done", "1")]
                    } else {
                        vec![row("new", "2")]
                    },
                ))
            },
            |_| 0,
            || Ok(()),
        )
        .unwrap();
        assert_eq!(chosen.title.as_str(), "new");
        assert_eq!(offsets, vec![0, 24]);
    }

    #[test]
    fn random_search_checks_cancellation_before_another_page() {
        let mut offsets = Vec::new();
        let mut checks = 0;
        let result = pick_random(
            &[],
            |offset| {
                offsets.push(offset);
                Ok((48, Vec::new()))
            },
            |_| 0,
            || {
                checks += 1;
                if checks == 3 {
                    Err("cancelled".into())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result.unwrap_err(), "cancelled");
        assert_eq!(offsets, [0]);
    }

    #[test]
    fn random_search_reports_incomplete_large_catalog_instead_of_claiming_all_downloaded() {
        let mut calls = 0;
        let result = pick_random(
            &[],
            |_| {
                calls += 1;
                Ok((24 * 200, Vec::new()))
            },
            |_| 0,
            || Ok(()),
        );
        assert!(result.unwrap_err().contains("100 páginas"));
        assert_eq!(calls, 100);
    }

    #[test]
    fn helper_lines_are_bounded_and_preserve_binary_framing() {
        let mut reader = BufReader::new(&b"header\n\x00\xff"[..]);
        let mut line = String::new();
        assert!(read_helper_line(&mut reader, &mut line).unwrap());
        assert_eq!(line, "header\n");
        let mut remaining = Vec::new();
        reader.read_to_end(&mut remaining).unwrap();
        assert_eq!(remaining, [0, 255]);
        let oversized = vec![b'x'; MAX_HELPER_LINE as usize + 1];
        assert!(read_helper_line(&mut BufReader::new(&oversized[..]), &mut line).is_err());
        assert!(read_helper_line(&mut BufReader::new(&b"\xff\n"[..]), &mut line).is_err());
        assert!(!read_helper_line(&mut BufReader::new(&b""[..]), &mut line).unwrap());
    }
}

fn call_blob(args: &[&OsStr], max_bytes: u64) -> Result<Vec<u8>, String> {
    let mut child = Command::new(helper_path()?)
        .arg("--slint-tablist")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|error| format!("No se pudo iniciar el auxiliar de Tablist: {error}"))?;
    let result = (|| {
        let mut reader = BufReader::new(child.stdout.take().ok_or("Sin salida del auxiliar")?);
        let mut line = String::new();
        loop {
            if !read_helper_line(&mut reader, &mut line)? {
                return Err("El auxiliar no devolvió los datos de Tablist".to_string());
            }
            if let Some(json) = line.strip_prefix("olooper-tablist ") {
                let value: Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
                if let Some(error) = value["error"].as_str() {
                    return Err(error.into());
                }
            }
            if let Some(size) = line.strip_prefix("olooper-tablist-binary ") {
                let size: u64 = size
                    .trim()
                    .parse()
                    .map_err(|_| "Tamaño inválido de Tablist")?;
                if size > max_bytes {
                    return Err("Datos de Tablist demasiado grandes".into());
                }
                let mut bytes = Vec::new();
                reader
                    .take(size)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if bytes.len() as u64 != size {
                    return Err("Descarga de Tablist incompleta".into());
                }
                return Ok(bytes);
            }
        }
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|error| error.to_string())?;
    let bytes = result?;
    if !status.success() {
        return Err(format!("El auxiliar de Tablist terminó con {status}"));
    }
    Ok(bytes)
}

pub struct Provider;

impl TablistProvider for Provider {
    fn resolve(&self, input: &str) -> Result<TablistPage, String> {
        let mut page = None;
        call(&[OsStr::new("resolve"), OsStr::new(input)], |value| {
            if let Some(result) = value.get("resolved") {
                page = Some(result.clone());
            }
        })?;
        serde_json::from_value(page.ok_or("Tablist no devolvió el looper")?)
            .map_err(|error| format!("Respuesta inválida de Tablist: {error}"))
    }

    fn cover(&self, path: &str, referrer: &str) -> Result<Vec<u8>, String> {
        call_blob(
            &[OsStr::new("cover"), OsStr::new(path), OsStr::new(referrer)],
            10 * 1024 * 1024,
        )
    }

    fn track(&self, track: &TablistTrack, referrer: &str) -> Result<Vec<u8>, String> {
        let json = serde_json::to_string(track).map_err(|error| error.to_string())?;
        call_blob(
            &[OsStr::new("track"), OsStr::new(&json), OsStr::new(referrer)],
            512 * 1024 * 1024,
        )
    }
}
