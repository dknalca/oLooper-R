//! Waveform peaks: decode → mono mixdown → per-bucket max-abs, normalized.
//!
//! The frontend renders aggregate peaks rather than decoding each frame. For
//! file-backed audio, the backend also maintains a bounded persistent cache
//! keyed by file identity, bucket count and algorithm version.

pub use crate::waveform::{
    clamp_buckets, from_buffer, from_buffer_checked, WaveformData, MAX_BUCKETS, MIN_BUCKETS,
};

const CACHE_ALGORITHM_VERSION: u8 = 2;
const MAX_CACHE_ENTRY_BYTES: u64 = 512 * 1024;
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CACHE_FILES: usize = 512;

/// Decode bytes and compute peaks in one step.
pub fn compute(data: &[u8], buckets: usize) -> Result<WaveformData, String> {
    let buf = crate::decode::decode_bytes(data)?;
    Ok(from_buffer(&buf, buckets))
}

fn cache_key(path: &std::path::Path, buckets: usize) -> Result<String, String> {
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("cannot resolve audio path: {e}"))?;
    let meta = canonical
        .metadata()
        .map_err(|e| format!("cannot inspect audio path: {e}"))?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|time| time.as_nanos())
        .unwrap_or(0);
    Ok(crate::embedded::sha256_hex(
        format!(
            "v{}:{}:{}:{modified}:{}",
            CACHE_ALGORITHM_VERSION,
            canonical.display(),
            meta.len(),
            clamp_buckets(buckets)
        )
        .as_bytes(),
    ))
}

/// Disk-cache target for a (path, bucket-count) pair. `None` when the path
/// cannot be resolved (missing file, permission error).
fn cache_target(
    cache_dir: &std::path::Path,
    path: &std::path::Path,
    buckets: usize,
) -> Option<std::path::PathBuf> {
    cache_key(path, buckets)
        .ok()
        .map(|key| cache_dir.join(format!("{key}.json")))
}

/// Lock-free disk lookup: returns cached peaks without needing the audio
/// buffer, so cache hits never touch the engine.
pub fn cache_lookup(
    cache_dir: &std::path::Path,
    path: &std::path::Path,
    buckets: usize,
) -> Option<WaveformData> {
    let buckets = clamp_buckets(buckets);
    let target = cache_target(cache_dir, path, buckets)?;
    let data = crate::bounded_io::read(&target, MAX_CACHE_ENTRY_BYTES).ok()?;
    let cached = serde_json::from_slice::<WaveformData>(&data).ok()?;
    (cached.buckets == buckets
        && cached.peaks.len() == buckets
        && cached.duration_ms <= crate::audio::MAX_DURATION_MS
        && cached
            .peaks
            .iter()
            .all(|peak| peak.is_finite() && (0.0..=1.0).contains(peak)))
    .then_some(cached)
}

/// Best-effort atomic store of derived peaks. Never fails the caller.
pub fn cache_store(
    cache_dir: &std::path::Path,
    path: &std::path::Path,
    buckets: usize,
    waveform: &WaveformData,
) {
    let buckets = clamp_buckets(buckets);
    let Some(target) = cache_target(cache_dir, path, buckets) else {
        return;
    };
    if std::fs::create_dir_all(cache_dir).is_ok() {
        if let Ok(data) = serde_json::to_vec(waveform) {
            use std::io::Write;
            if data.len() as u64 > MAX_CACHE_ENTRY_BYTES {
                return;
            }
            if let Ok(mut temporary) = tempfile::NamedTempFile::new_in(cache_dir) {
                if temporary.write_all(&data).is_ok() {
                    let _ = temporary.persist(&target);
                    prune_cache(cache_dir);
                }
            }
        }
    }
}

fn prune_cache(directory: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut files = std::collections::BinaryHeap::new();
    let mut bytes = 0u64;
    for entry in entries.filter_map(Result::ok) {
        let candidate = (|| {
            if entry.path().extension()?.to_str()? != "json" {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            Some((
                metadata.modified().unwrap_or(std::time::UNIX_EPOCH),
                metadata.len(),
                entry.path(),
            ))
        })();
        let Some(candidate) = candidate else {
            continue;
        };
        bytes = bytes.saturating_add(candidate.1);
        files.push(std::cmp::Reverse(candidate));
        while bytes > MAX_CACHE_BYTES || files.len() > MAX_CACHE_FILES {
            let Some(std::cmp::Reverse((_, size, path))) = files.pop() else {
                break;
            };
            if std::fs::remove_file(path).is_err() {
                return;
            }
            bytes = bytes.saturating_sub(size);
        }
    }
}

/// Read a derived waveform cache entry or calculate and atomically store it.
pub fn cached_from_buffer(
    cache_dir: &std::path::Path,
    path: &std::path::Path,
    buckets: usize,
    buffer: &crate::audio::LoopBuffer,
) -> Result<WaveformData, String> {
    let buckets = clamp_buckets(buckets);
    if let Some(cached) = cache_lookup(cache_dir, path, buckets) {
        return Ok(cached);
    }
    let waveform = from_buffer(buffer, buckets);
    cache_store(cache_dir, path, buckets, &waveform);
    Ok(waveform)
}

#[cfg(test)]
#[path = "waveform_tests.rs"]
mod tests;
