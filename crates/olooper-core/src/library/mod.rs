//! Persistent library: SQLite catalog, managed audio and source-backed sounds.
//!
//! Extracted/custom audio is stored in human-browsable library directories;
//! embedded tracks are decoded from the original or an optional managed copy of
//! their SWF/EXE source. The catalog owns track identities and practice regions,
//! while managed audio tags are authoritative for editable Serato cues. File
//! replacement and removal use staged writes or recoverable quarantine; original
//! external sources must never be deleted.

use std::collections::{BTreeMap, HashSet};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{Connection, OptionalExtension as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::import::swf::Sound;

use crate::file_availability::FileAvailability;

mod bpm;
mod folders;
pub use bpm::BpmOutcome;
pub use bpm::TempoSuggestion;
pub use folders::{FolderScan, LinkedFolder};
mod operations;
mod portable;
mod recovery;
mod serato;

pub(crate) use crate::embedded::decode_embedded_sound_file;

/// Current schema version (`PRAGMA user_version`).
const SCHEMA_VERSION: i32 = 11;

pub use crate::catalog::{FailedSound, ImportReport, Playlist, Track};

fn estimate(buf: &crate::audio::LoopBuffer) -> Option<crate::analysis::BpmEstimate> {
    estimate_with_context(buf, crate::analysis::TempoContext::GeneralAudio)
}

fn estimate_with_context(
    buf: &crate::audio::LoopBuffer,
    context: crate::analysis::TempoContext,
) -> Option<crate::analysis::BpmEstimate> {
    crate::analysis::estimate_checked(buf, context, || crate::check_cancelled().is_err())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn cue_label_for_slot(slot: i64) -> String {
    char::from(b'A' + slot.saturating_sub(1) as u8).to_string()
}

fn ensure_default_serato_cue(metadata: &mut SeratoMetadata) -> bool {
    let mut changed = false;
    if metadata
        .cues
        .iter()
        .find(|cue| cue.slot == 1)
        .is_none_or(|cue| cue.position_ms != 0)
    {
        metadata.cues.retain(|cue| cue.slot != 1);
        metadata.cues.push(SeratoCue {
            slot: 1,
            label: cue_label_for_slot(1),
            position_ms: 0,
        });
        changed = true;
    }
    metadata.cues.sort_by_key(|cue| cue.slot);
    metadata.loops.sort_by_key(|saved| saved.slot);
    changed
}

fn looper_audio_tags(looper: &str) -> (Option<String>, String) {
    for separator in [" - ", " – ", " — ", " ‐ "] {
        if let Some((artist, album)) = looper.split_once(separator) {
            let artist = artist.trim();
            let album = album.trim();
            if !artist.is_empty() && !album.is_empty() {
                return (Some(artist.to_string()), album.to_string());
            }
        }
    }
    (None, looper.trim().to_string())
}

pub fn sha256_hex(data: &[u8]) -> String {
    digest_hex(&Sha256::digest(data))
}

fn digest_hex(digest: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(digest.len() * 2);
    for byte in digest {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    output
}

fn copy_file_noclobber(source: &Path, destination: &Path) -> std::io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing parent"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    let mut input = crate::bounded_io::open_regular(source)?;
    crate::bounded_io::copy(&mut input, temporary.as_file_mut(), 512 * 1024 * 1024)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(destination)
        .map(|_| ())
        .map_err(|error| error.error)
}

fn write_bytes_noclobber(bytes: &[u8], destination: &Path) -> std::io::Result<()> {
    let parent = destination
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing parent"))?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    use std::io::Write;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(destination)
        .map(|_| ())
        .map_err(|error| error.error)
}

/// Strip path separators, `..`, control chars; cap length. Never empty.
pub fn sanitize_name(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| {
            if c.is_alphanumeric()
                || matches!(c, ' ' | '-' | '–' | '—' | '‐' | '_' | '.' | '(' | ')')
            {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Collapse repeats of the replacement without allocating per char.
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let s = s.trim().trim_matches(['.', '_', ' ']).to_string();
    let mut s: String = s.chars().take(80).collect();
    if is_windows_reserved_name(&s) {
        s.insert(0, '_');
    }
    if s.is_empty() {
        "untitled".to_string()
    } else {
        s
    }
}

fn extracted_group_directory_name(looper: &str, source_hash: &str) -> String {
    let label: String = sanitize_name(looper).chars().take(56).collect();
    let identity = sha256_hex(source_hash.as_bytes());
    format!("{label}-{}", &identity[..16])
}

fn playlist_name(raw: &str) -> Result<String, String> {
    if raw.trim().is_empty() {
        return Err("playlist name cannot be empty".to_string());
    }
    Ok(sanitize_name(raw))
}

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

/// Legacy SQLite cue/loop entry, read only while migrating old libraries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoopSlot {
    pub id: i64,
    pub track_id: i64,
    pub slot: i64,
    pub label: String,
    pub cue_ms: i64,
    pub loop_start_ms: i64,
    pub loop_end_ms: i64,
    pub enabled: bool,
}

/// A hot cue stored in the track's audio metadata. `slot` is one-based in oLooper;
/// Serato's Markers2 uses zero-based cue indexes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeratoCue {
    pub slot: i64,
    pub label: String,
    pub position_ms: i64,
}

/// A Serato saved loop retained for tag preservation; oLooper does not edit or show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeratoLoop {
    pub slot: i64,
    pub label: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// CUE and BPM values managed by oLooper, plus Serato loops retained on read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SeratoMetadata {
    pub cues: Vec<SeratoCue>,
    pub loops: Vec<SeratoLoop>,
    pub bpm: Option<f64>,
}

/// Playback metadata carries the effective catalog BPM provenance atomically.
#[derive(Debug, Clone, Serialize)]
pub struct SeratoMetadataSnapshot {
    #[serde(flatten)]
    pub metadata: SeratoMetadata,
    pub bpm_source: Option<String>,
    pub bpm_confidence: Option<f64>,
}

pub struct Library {
    conn: Connection,
    pub root: PathBuf,
    operations: std::sync::Arc<operations::Operations>,
}

struct GroupLocation {
    file_path: PathBuf,
    embedded: bool,
    source_type: String,
    source_managed: bool,
}

#[derive(Serialize, Deserialize)]
struct QuarantinedFiles {
    directory: PathBuf,
    moved: Vec<(PathBuf, PathBuf)>,
}

static NEXT_DELETE_QUARANTINE: AtomicU64 = AtomicU64::new(1);

impl Library {
    /// Open (creating) `root/olooper.db`, making the library root, migrating.
    /// One transaction per migration step; version set only on success.
    pub fn open(root: &Path) -> Result<Self, String> {
        Self::open_catalog(root, true)
    }

    /// Open an existing catalog without creating a database if it has vanished.
    pub fn open_existing(root: &Path) -> Result<Self, String> {
        Self::open_catalog(root, false)
    }

    fn open_catalog(root: &Path, create: bool) -> Result<Self, String> {
        let ensure_custom_loops = || {
            std::fs::create_dir_all(root.join("Custom Loops"))
                .map_err(|e| format!("cannot create library dirs: {e}"))
        };
        if create {
            ensure_custom_loops()?;
        }
        let operations = operations::acquire(root)?;
        let _guard = operations.lock.lock();
        let mut flags = rusqlite::OpenFlags::default();
        flags.set(rusqlite::OpenFlags::SQLITE_OPEN_CREATE, create);
        let conn = Connection::open_with_flags(root.join("olooper.db"), flags)
            .map_err(|e| format!("cannot open library database: {e}"))?;
        if !create {
            ensure_custom_loops()?;
        }
        // Enable foreign key enforcement (off by default in SQLite).
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(|e| format!("cannot enable foreign keys: {e}"))?;
        // WAL lets a background import connection write while the main
        // connection serves readers (library list, waveform). Persists in
        // the db file; re-asserted on every open. Busy timeout absorbs
        // short writer/writer contention instead of failing reads.
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")
            .map_err(|e| format!("cannot set WAL mode: {e}"))?;
        migrate(&conn)?;
        let library = Self {
            conn,
            root: root.to_path_buf(),
            operations: operations.clone(),
        };
        library.relocate_portable()?;
        library.recover_quarantined()?;
        #[cfg(target_os = "windows")]
        library.recover_metadata_files()?;
        Ok(library)
    }

    pub fn schema_version(&self) -> Result<i32, String> {
        self.conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| e.to_string())
    }

    pub fn source_reference_count(&self, path: &str) -> Result<i64, String> {
        self.conn
            .query_row(
                "SELECT COUNT(*) FROM tracks WHERE source_path=?1 OR file_path=?1",
                [path],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn cache_directory(&self, parts: &[&str]) -> Result<PathBuf, String> {
        let _guard = self.operations.lock.lock();
        let root = self.root.canonicalize().map_err(|e| e.to_string())?;
        let mut path = root.clone();
        for part in parts {
            if std::path::Path::new(part).components().count() != 1
                || !matches!(
                    std::path::Path::new(part).components().next(),
                    Some(std::path::Component::Normal(_))
                )
            {
                return Err("invalid managed directory".into());
            }
            path.push(part);
            match std::fs::create_dir(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.to_string()),
            }
            path = path.canonicalize().map_err(|e| e.to_string())?;
            if !path.starts_with(&root) || !path.is_dir() {
                return Err("cache directory escapes the library".into());
            }
        }
        Ok(path)
    }

    pub fn list_tracks(&self) -> Result<Vec<Track>, String> {
        self.query_tracks(None, None)
    }

    /// Read catalog metadata without filesystem probes. `exists` is false
    /// until the caller checks each track's path.
    pub fn list_tracks_metadata(&self) -> Result<Vec<Track>, String> {
        self.query_tracks_with_availability(None, None, |_| false)
    }

    /// Read an existing catalog on a background thread without migrations or recovery.
    pub fn read_tracks(root: &Path) -> Result<Vec<Track>, String> {
        let conn = Connection::open_with_flags(
            root.join("olooper.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|error| error.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| error.to_string())?;
        Self {
            conn,
            root: root.to_path_buf(),
            operations: operations::acquire(root)?,
        }
        .list_tracks()
    }

    fn query_tracks(
        &self,
        id: Option<i64>,
        source_hash: Option<&str>,
    ) -> Result<Vec<Track>, String> {
        let mut availability = FileAvailability::new(|path: &str| Path::new(path).is_file());
        self.query_tracks_with_availability(id, source_hash, |path| availability.is_file(path))
    }

    fn query_tracks_with_availability(
        &self,
        id: Option<i64>,
        source_hash: Option<&str>,
        mut is_file: impl FnMut(&str) -> bool,
    ) -> Result<Vec<Track>, String> {
        // Keep point lookups indexable, and never stat every library file merely
        // to load or edit one row. The row projection stays shared with listing.
        let predicate = match (id, source_hash) {
            (Some(_), _) => "id=?1 AND (?2 IS NULL OR source_hash=?2)",
            (None, Some(_)) => "?1 IS NULL AND source_hash=?2",
            (None, None) => "?1 IS NULL AND ?2 IS NULL",
        };
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT id,title,looper_name,file_path,source_type,source_path,source_hash,\
                 source_sound_id,codec,sample_rate,channels,duration_ms,seek_samples,trimmed_leading,\
                 bpm,bpm_confidence,bpm_source,primary_cue_ms,loop_start_ms,\
                   loop_end_ms,loop_enabled,loop_start_frame,loop_end_frame,loop_origin,\
                 loop_quality,loop_needs_review,total_frames,imported_at,updated_at,favorite,tags,last_played_at,audio_storage,source_managed \
                  FROM tracks WHERE {predicate} ORDER BY id",
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params![id, source_hash], |r| {
                let file_path: String = r.get(3)?;
                let id: i64 = r.get(0)?;
                let audio_storage: String = r.get(32)?;
                Ok(Track {
                    id,
                    title: r.get(1)?,
                    looper_name: r.get(2)?,
                    file_path: file_path.clone(),
                    playback_path: if audio_storage == "embedded" {
                        format!("embedded:{id}")
                    } else {
                        file_path.clone()
                    },
                    exists: is_file(&file_path),
                    audio_storage: audio_storage.clone(),
                    source_type: r.get(4)?,
                    source_path: r.get(5)?,
                    source_managed: r.get::<_, i64>(33)? != 0,
                    source_hash: r.get(6)?,
                    source_sound_id: r.get(7)?,
                    codec: r.get(8)?,
                    sample_rate: r.get(9)?,
                    channels: r.get(10)?,
                    duration_ms: r.get(11)?,
                    seek_samples: r.get(12)?,
                    trimmed_leading: r.get(13)?,
                    bpm: r.get(14)?,
                    bpm_confidence: r.get(15)?,
                    bpm_source: r.get(16)?,
                    primary_cue_ms: r.get(17)?,
                    loop_start_ms: r.get(18)?,
                    loop_end_ms: r.get(19)?,
                    loop_enabled: r.get(20)?,
                    loop_start_frame: r.get(21)?,
                    loop_end_frame: r.get(22)?,
                    loop_origin: r.get(23)?,
                    loop_quality: r.get(24)?,
                    loop_needs_review: r.get(25)?,
                    total_frames: r.get(26)?,
                    imported_at: r.get(27)?,
                    updated_at: r.get(28)?,
                    favorite: r.get(29)?,
                    tags: r.get(30)?,
                    last_played_at: r.get(31)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn list_playlists(&self) -> Result<Vec<Playlist>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT playlists.id,playlists.name,playlist_tracks.track_id \
                 FROM playlists LEFT JOIN playlist_tracks \
                   ON playlist_tracks.playlist_id=playlists.id \
                 ORDER BY playlists.id,playlist_tracks.position",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })
            .map_err(|error| error.to_string())?;
        let mut playlists = BTreeMap::<i64, Playlist>::new();
        for row in rows {
            let (id, name, track_id) = row.map_err(|error| error.to_string())?;
            let playlist = playlists.entry(id).or_insert_with(|| Playlist {
                id,
                name,
                track_ids: Vec::new(),
            });
            if let Some(track_id) = track_id {
                playlist.track_ids.push(track_id);
            }
        }
        Ok(playlists.into_values().collect())
    }

    pub fn list_looper_order(&self) -> Result<Vec<String>, String> {
        let mut group_statement = self
            .conn
            .prepare("SELECT source_hash,MIN(id) FROM tracks GROUP BY source_hash")
            .map_err(|error| error.to_string())?;
        let group_rows = group_statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|error| error.to_string())?;
        let mut groups = group_rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;

        let mut order_statement = self
            .conn
            .prepare("SELECT source_hash,position FROM looper_order")
            .map_err(|error| error.to_string())?;
        let order_rows = order_statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|error| error.to_string())?;
        let positions = order_rows
            .collect::<Result<BTreeMap<_, _>, _>>()
            .map_err(|error| error.to_string())?;
        groups.sort_by_key(
            |(source_hash, first_track_id)| match positions.get(source_hash) {
                Some(position) => (0u8, *position, *first_track_id),
                None => (1u8, *first_track_id, *first_track_id),
            },
        );
        Ok(groups
            .into_iter()
            .map(|(source_hash, _)| source_hash)
            .collect())
    }

    pub fn reorder_loopers(&self, source_hashes: &[String]) -> Result<(), String> {
        let unique: HashSet<_> = source_hashes.iter().cloned().collect();
        if unique.len() != source_hashes.len() {
            return Err("looper order contains duplicate groups".to_string());
        }
        let current: HashSet<_> = self.list_looper_order()?.into_iter().collect();
        let requested: HashSet<_> = source_hashes.iter().cloned().collect();
        if current != requested {
            return Err("looper order must contain exactly the current groups".to_string());
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        tx.execute("DELETE FROM looper_order", [])
            .map_err(|error| error.to_string())?;
        {
            let mut insert = tx
                .prepare("INSERT INTO looper_order(source_hash,position) VALUES (?1,?2)")
                .map_err(|error| error.to_string())?;
            for (position, source_hash) in source_hashes.iter().enumerate() {
                insert
                    .execute(rusqlite::params![source_hash, position as i64])
                    .map_err(|error| error.to_string())?;
            }
        }
        tx.commit().map_err(|error| error.to_string())
    }

    pub fn create_playlist(&self, name: &str) -> Result<Playlist, String> {
        let name = playlist_name(name)?;
        let now = now_secs();
        self.conn
            .execute(
                "INSERT INTO playlists(name,created_at,updated_at) VALUES (?1,?2,?2)",
                rusqlite::params![name, now],
            )
            .map_err(|error| format!("cannot create playlist: {error}"))?;
        Ok(Playlist {
            id: self.conn.last_insert_rowid(),
            name,
            track_ids: Vec::new(),
        })
    }

    pub fn rename_playlist(&self, id: i64, name: &str) -> Result<(), String> {
        let name = playlist_name(name)?;
        let changed = self
            .conn
            .execute(
                "UPDATE playlists SET name=?1,updated_at=?2 WHERE id=?3",
                rusqlite::params![name, now_secs(), id],
            )
            .map_err(|error| format!("cannot rename playlist: {error}"))?;
        if changed == 0 {
            return Err(format!("playlist {id} not found"));
        }
        Ok(())
    }

    pub fn remove_playlist(&self, id: i64) -> Result<bool, String> {
        self.conn
            .execute("DELETE FROM playlists WHERE id=?1", [id])
            .map(|changed| changed == 1)
            .map_err(|error| error.to_string())
    }

    pub fn add_track_to_playlist(&self, playlist_id: i64, track_id: i64) -> Result<bool, String> {
        // Reserve the writer before reading positions so a concurrent commit
        // cannot invalidate the snapshot before the insert.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(|error| error.to_string())?;
        let playlist_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM playlists WHERE id=?1)",
                [playlist_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !playlist_exists {
            return Err(format!("playlist {playlist_id} not found"));
        }
        let track_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tracks WHERE id=?1)",
                [track_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !track_exists {
            return Err(format!("track {track_id} not found"));
        }
        let position: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(position)+1,0) FROM playlist_tracks WHERE playlist_id=?1",
                [playlist_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let changed = tx
            .execute(
                "INSERT INTO playlist_tracks(playlist_id,track_id,position) \
                 VALUES (?1,?2,?3) ON CONFLICT(playlist_id,track_id) DO NOTHING",
                rusqlite::params![playlist_id, track_id, position],
            )
            .map_err(|error| error.to_string())?;
        if changed == 1 {
            tx.execute(
                "UPDATE playlists SET updated_at=?1 WHERE id=?2",
                rusqlite::params![now_secs(), playlist_id],
            )
            .map_err(|error| error.to_string())?;
        }
        tx.commit().map_err(|error| error.to_string())?;
        Ok(changed == 1)
    }

    pub fn remove_track_from_playlist(
        &self,
        playlist_id: i64,
        track_id: i64,
    ) -> Result<bool, String> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        let changed = tx
            .execute(
                "DELETE FROM playlist_tracks WHERE playlist_id=?1 AND track_id=?2",
                rusqlite::params![playlist_id, track_id],
            )
            .map_err(|error| error.to_string())?;
        if changed == 1 {
            // Positions are ordering keys; gaps do not affect readers.
            tx.execute(
                "UPDATE playlists SET updated_at=?1 WHERE id=?2",
                rusqlite::params![now_secs(), playlist_id],
            )
            .map_err(|error| error.to_string())?;
        }
        tx.commit().map_err(|error| error.to_string())?;
        Ok(changed == 1)
    }

    pub fn reorder_playlist(&self, playlist_id: i64, track_ids: &[i64]) -> Result<(), String> {
        let unique: HashSet<_> = track_ids.iter().copied().collect();
        if unique.len() != track_ids.len() {
            return Err("playlist order contains duplicate tracks".to_string());
        }
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(|error| error.to_string())?;
        let playlist_exists: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM playlists WHERE id=?1)",
                [playlist_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        if !playlist_exists {
            return Err(format!("playlist {playlist_id} not found"));
        }
        let mut statement = tx
            .prepare("SELECT track_id FROM playlist_tracks WHERE playlist_id=?1")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([playlist_id], |row| row.get::<_, i64>(0))
            .map_err(|error| error.to_string())?;
        let current = rows
            .collect::<Result<HashSet<_>, _>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        if current.len() != unique.len() || current != unique {
            return Err("playlist order must contain exactly its current tracks".to_string());
        }
        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id=?1",
            [playlist_id],
        )
        .map_err(|error| error.to_string())?;
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO playlist_tracks(playlist_id,track_id,position) \
                     VALUES (?1,?2,?3)",
                )
                .map_err(|error| error.to_string())?;
            for (position, track_id) in track_ids.iter().enumerate() {
                insert
                    .execute(rusqlite::params![playlist_id, track_id, position as i64])
                    .map_err(|error| error.to_string())?;
            }
        }
        tx.execute(
            "UPDATE playlists SET updated_at=?1 WHERE id=?2",
            rusqlite::params![now_secs(), playlist_id],
        )
        .map_err(|error| error.to_string())?;
        tx.commit().map_err(|error| error.to_string())
    }

    pub fn get_track(&self, id: i64) -> Result<Option<Track>, String> {
        Ok(self.query_tracks(Some(id), None)?.into_iter().next())
    }

    pub fn playback_request(&self, id: i64) -> Result<crate::player::AudioLoadRequest, String> {
        let _guard = self.operations.lock.lock();
        let track = self
            .get_track(id)?
            .ok_or_else(|| format!("track {id} not found"))?;
        if !track.exists {
            return Err(format!("Audio file is missing: {}", track.file_path));
        }
        let path = self.managed_source_path_for_track(&track)?;
        let practice = (
            track.loop_start_frame.max(0) as u64,
            track.loop_end_frame.max(0) as u64,
            track.loop_enabled,
        );
        if track.audio_storage == "embedded" {
            if !matches!(track.source_type.as_str(), "swf" | "exe") {
                return Err("embedded audio must belong to an SWF/EXE source".to_string());
            }
            let sound_id = u16::try_from(track.source_sound_id)
                .map_err(|_| "embedded sound ID is invalid".to_string())?;
            Ok(crate::player::AudioLoadRequest::embedded_sound(
                track.playback_path,
                path.to_string_lossy().to_string(),
                track.source_type,
                sound_id,
                track.source_hash,
            )
            .with_practice(practice.0, practice.1, practice.2))
        } else {
            Ok(crate::player::AudioLoadRequest::file(
                track.playback_path,
                path.to_string_lossy().to_string(),
            )
            .with_practice(practice.0, practice.1, practice.2))
        }
    }

    /// Restore a user-selected backup without replacing an existing file or
    /// changing the track ID, playlist membership or practice settings.
    pub fn restore_missing_audio(&self, id: i64, replacement: &Path) -> Result<(), String> {
        self.restore_missing_file(id, replacement, false, false)
    }

    /// Restore audio whose identity cannot be verified after explicit user consent.
    /// Format and duration still have to match the catalog.
    pub fn restore_missing_audio_confirmed(
        &self,
        id: i64,
        replacement: &Path,
    ) -> Result<(), String> {
        self.restore_missing_file(id, replacement, false, true)
    }

    /// Restore a looper's original container, including for extracted tracks.
    pub fn restore_missing_source(&self, id: i64, replacement: &Path) -> Result<(), String> {
        self.restore_missing_file(id, replacement, true, false)
    }

    fn restore_missing_file(
        &self,
        id: i64,
        replacement: &Path,
        source: bool,
        identity_confirmed: bool,
    ) -> Result<(), String> {
        let _guard = self.operations.lock.lock();
        let track = self.get_track(id)?.ok_or("track no longer exists")?;
        if source && !matches!(track.source_type.as_str(), "swf" | "exe") {
            return Err("this track has no SWF/EXE source".into());
        }
        let container = source || track.audio_storage == "embedded";
        let destination = Path::new(if source {
            &track.source_path
        } else {
            &track.file_path
        });
        match std::fs::symlink_metadata(destination) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot inspect original path: {error}")),
            Ok(_) => return Err("the original path is already occupied".into()),
        }
        let replacement = replacement
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let chosen_extension = replacement.extension().and_then(|value| value.to_str());
        let original_extension = destination.extension().and_then(|value| value.to_str());
        if !matches!((chosen_extension, original_extension), (Some(chosen), Some(original)) if chosen.eq_ignore_ascii_case(original))
        {
            return Err("the replacement must have the same file extension".into());
        }
        let bytes = crate::bounded_io::read(&replacement, 512 * 1024 * 1024)?;
        if container {
            if sha256_hex(&bytes) != track.source_hash {
                return Err("this SWF/EXE is not the original looper".into());
            }
            if !track.source_managed {
                let path = replacement.to_str().ok_or("invalid replacement path")?;
                self.conn.execute(
                    "UPDATE tracks SET
                       file_path=CASE WHEN audio_storage='embedded' AND file_path=?3 THEN ?1 ELSE file_path END,
                       source_path=?1, updated_at=?2
                     WHERE source_type IN ('swf','exe') AND source_hash=?4 AND source_managed=0
                       AND (source_path=?3 OR (audio_storage='embedded' AND file_path=?3))",
                    rusqlite::params![path, now_secs(), destination.to_str().ok_or("invalid original path")?, track.source_hash],
                )
                    .map_err(|error| error.to_string())?;
                return Ok(());
            }
        } else {
            let decoded = crate::decode::decode_bytes(&bytes)?;
            // Old catalog rows may not store a frame count. A small duration
            // tolerance covers encoder padding and legacy millisecond rounding.
            if i64::from(decoded.rate) != track.sample_rate
                || i64::from(decoded.channels) != track.channels
                || decoded
                    .duration_ms()
                    .abs_diff(track.duration_ms.max(0) as u64)
                    > 50
            {
                return Err(
                    "the replacement audio does not match the stored duration or format".into(),
                );
            }
            if !(track.source_type == "custom" && sha256_hex(&bytes) == track.source_hash)
                && !identity_confirmed
            {
                return Err("the replacement audio identity cannot be verified; explicit confirmation is required".into());
            }
        }
        // The parent may have been deleted. Recreate only normal components
        // under the resolved library root and never traverse directory symlinks.
        let root = self
            .root
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let relative = destination
            .strip_prefix(&root)
            .or_else(|_| destination.strip_prefix(&self.root))
            .map_err(|_| "the original path is outside the library")?;
        let mut parent = root;
        for component in relative.parent().ok_or("invalid destination")?.components() {
            let std::path::Component::Normal(name) = component else {
                return Err("invalid destination directory".into());
            };
            parent.push(name);
            match std::fs::create_dir(&parent) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.to_string()),
            }
            if !std::fs::symlink_metadata(&parent)
                .map_err(|error| error.to_string())?
                .file_type()
                .is_dir()
            {
                return Err("a destination directory is not a regular directory".into());
            }
        }
        self.atomic_write(
            &parent.join(relative.file_name().ok_or("invalid destination")?),
            &bytes,
        )?;
        Ok(())
    }

    fn managed_source_path_for_track(&self, track: &Track) -> Result<PathBuf, String> {
        let path = Path::new(&track.file_path)
            .canonicalize()
            .map_err(|error| format!("cannot resolve track source: {error}"))?;
        if track.audio_storage == "embedded" && matches!(track.source_type.as_str(), "swf" | "exe")
        {
            if !path.is_file() {
                return Err("looper source is not a regular file".to_string());
            }
            return Ok(path);
        }
        let root = self
            .root
            .canonicalize()
            .map_err(|error| format!("cannot resolve library root: {error}"))?;
        if !path.starts_with(root) || !path.is_file() {
            return Err("track source is not a regular file in the managed library".to_string());
        }
        Ok(path)
    }

    /// Resolve the library-owned SWF/EXE copy for a track. Original files
    /// outside `loopersFlash` and symlinks are never eligible for deletion.
    fn managed_container_path_for_track(&self, track: &Track) -> Result<Option<PathBuf>, String> {
        if !track.source_managed || !matches!(track.source_type.as_str(), "swf" | "exe") {
            return Ok(None);
        }
        let candidate = PathBuf::from(&track.source_path);
        let metadata = match std::fs::symlink_metadata(&candidate) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("cannot inspect imported source: {error}")),
        };
        if !metadata.file_type().is_file() {
            return Ok(None);
        }
        let root = self
            .root
            .canonicalize()
            .map_err(|error| format!("cannot resolve library root: {error}"))?;
        let source_dir = match root.join("loopersFlash").canonicalize() {
            Ok(directory) if directory.starts_with(&root) => directory,
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("cannot resolve imported source folder: {error}")),
        };
        let path = match candidate.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("cannot resolve imported source: {error}")),
        };
        if path.parent() != Some(source_dir.as_path())
            || path.extension().and_then(|extension| extension.to_str())
                != Some(track.source_type.as_str())
        {
            return Ok(None);
        }
        Ok(Some(path))
    }

    pub fn managed_audio_path_for_track(&self, id: i64) -> Result<PathBuf, String> {
        let track = self
            .get_track(id)?
            .ok_or_else(|| format!("track {id} not found"))?;
        if track.audio_storage != "extracted" {
            return Err("source-backed audio has no managed audio file".to_string());
        }
        let path = Path::new(&track.file_path)
            .canonicalize()
            .map_err(|error| format!("cannot resolve track audio: {error}"))?;
        let root = self
            .root
            .canonicalize()
            .map_err(|error| format!("cannot resolve library root: {error}"))?;
        if !path.starts_with(&root) {
            return Err("track audio is outside the managed library".to_string());
        }
        if !path.is_file() {
            return Err("track audio is not a regular file".to_string());
        }
        Ok(path)
    }

    pub fn tablist_import_counts(&self) -> Result<Vec<TablistImportCount>, String> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT source_path,COUNT(*) FROM tracks WHERE source_type='tablist' GROUP BY source_path",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                let count: i64 = row.get(1)?;
                Ok(TablistImportCount {
                    source_path: row.get(0)?,
                    tracks: count.max(0) as usize,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    }

    /// Choose a playable library track at random, avoiding the current track
    /// when another playable track is available.
    pub fn random_track(
        &self,
        exclude_id: Option<i64>,
        source_hash: Option<&str>,
    ) -> Result<Option<Track>, String> {
        self.random_track_with(
            exclude_id,
            source_hash,
            |count| {
                let random: i64 = self
                    .conn
                    .query_row("SELECT random()", [], |row| row.get(0))
                    .map_err(|error| error.to_string())?;
                Ok(random.unsigned_abs() as usize % count)
            },
            |path: &str| Path::new(path).is_file(),
        )
    }

    fn random_track_with(
        &self,
        exclude_id: Option<i64>,
        source_hash: Option<&str>,
        mut choose: impl FnMut(usize) -> Result<usize, String>,
        probe: impl FnMut(&str) -> bool,
    ) -> Result<Option<Track>, String> {
        // Read only IDs/paths, not every track's metadata and file status. Drop the
        // reader before the point lookups, so writers are not held by this scan.
        let mut candidates = {
            let predicate = if source_hash.is_some() {
                "source_hash=?1"
            } else {
                "?1 IS NULL"
            };
            let mut statement = self
                .conn
                .prepare(&format!(
                    "SELECT id,file_path FROM tracks WHERE {predicate} ORDER BY id"
                ))
                .map_err(|error| error.to_string())?;
            let rows = statement
                .query_map([source_hash], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| error.to_string())?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|error| error.to_string())?
        };
        let mut fallback = None;
        candidates.retain(|(id, path)| {
            if Some(*id) == exclude_id {
                fallback = Some((*id, path.clone()));
                false
            } else {
                true
            }
        });
        let mut availability = FileAvailability::new(probe);
        // Random draws without replacement: missing files cannot favor nearby
        // IDs or weight a shared embedded container as one track. Hydrate only
        // attempted candidates, rechecking their row and scope after the scan.
        while !candidates.is_empty() {
            let index = choose(candidates.len())?;
            let (id, path) = candidates.swap_remove(index);
            if !availability.is_file(&path) {
                continue;
            }
            if let Some(track) = self
                .query_tracks_with_availability(Some(id), source_hash, |path| {
                    availability.is_file(path)
                })?
                .into_iter()
                .find(|track| track.exists)
            {
                return Ok(Some(track));
            }
        }
        // Repeat the current track only when no other candidate is playable.
        match fallback {
            Some((id, path)) if availability.is_file(&path) => Ok(self
                .query_tracks_with_availability(Some(id), source_hash, |path| {
                    availability.is_file(path)
                })?
                .into_iter()
                .find(|track| track.exists)),
            _ => Ok(None),
        }
    }

    /// Insert or return the existing row id on `(source_hash, source_sound_id)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_track(
        &self,
        title: &str,
        looper_name: &str,
        file_path: &Path,
        source_type: &str,
        source_path: &str,
        source_hash: &str,
        source_sound_id: i64,
        exe_offset: Option<i64>,
        exe_length: Option<i64>,
        codec: &str,
        buf: &crate::player::LoopBuffer,
        seek_samples: i64,
        trimmed_leading: i64,
    ) -> Result<(i64, bool), String> {
        self.add_track_with_storage(
            title,
            looper_name,
            file_path,
            source_type,
            source_path,
            source_hash,
            source_sound_id,
            exe_offset,
            exe_length,
            codec,
            buf,
            seek_samples,
            trimmed_leading,
            "extracted",
            matches!(source_type, "swf" | "exe"),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn add_track_with_storage(
        &self,
        title: &str,
        looper_name: &str,
        file_path: &Path,
        source_type: &str,
        source_path: &str,
        source_hash: &str,
        source_sound_id: i64,
        exe_offset: Option<i64>,
        exe_length: Option<i64>,
        codec: &str,
        buf: &crate::player::LoopBuffer,
        seek_samples: i64,
        trimmed_leading: i64,
        audio_storage: &str,
        source_managed: bool,
    ) -> Result<(i64, bool), String> {
        if !matches!(audio_storage, "extracted" | "embedded") {
            return Err("unknown audio storage mode".to_string());
        }
        let now = now_secs();
        let duration = buf.duration_ms() as i64;
        let total_frames = buf.frames() as i64;
        let n = self
            .conn
            .execute(
                "INSERT INTO tracks(\
                 title,looper_name,file_path,source_type,source_path,source_hash,source_sound_id,\
                 exe_offset,exe_length,codec,sample_rate,channels,duration_ms,\
                 seek_samples,trimmed_leading,\
                 primary_cue_ms,loop_start_ms,loop_end_ms,loop_enabled,\
                 loop_start_frame,loop_end_frame,loop_origin,loop_quality,loop_needs_review,total_frames,\
                   imported_at,updated_at,audio_storage,source_managed) \
                   VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,\
                     0,0,?13,1,0,?16,'manual',1.0,0,?16,?17,?17,?18,?19) \
                 ON CONFLICT(source_hash,source_sound_id) DO NOTHING",
                rusqlite::params![
                    title,
                    looper_name,
                    file_path.to_str().ok_or("non-UTF8 path")?,
                    source_type,
                    source_path,
                    source_hash,
                    source_sound_id,
                    exe_offset,
                    exe_length,
                    codec,
                    buf.rate as i64,
                    buf.channels as i64,
                    duration,
                    seek_samples,
                    trimmed_leading,
                    total_frames,
                    now,
                    audio_storage,
                    source_managed as i64,
                ],
            )
            .map_err(|e| e.to_string())?;
        if n == 1 {
            Ok((self.conn.last_insert_rowid(), true))
        } else {
            let id: i64 = self
                .conn
                .query_row(
                    "SELECT id FROM tracks WHERE source_hash=?1 AND source_sound_id=?2",
                    rusqlite::params![source_hash, source_sound_id],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            Ok((id, false))
        }
    }

    pub fn update_cue_loop(
        &self,
        id: i64,
        cue_ms: i64,
        start_ms: i64,
        end_ms: i64,
        enabled: bool,
    ) -> Result<Track, String> {
        let t = self
            .get_track(id)?
            .ok_or_else(|| format!("track {id} not found"))?;
        if cue_ms < 0 || cue_ms > t.duration_ms {
            return Err("cue outside track duration".to_string());
        }
        crate::player::check_region(start_ms as u64, end_ms as u64, t.duration_ms as u64)?;
        // Use stored total_frames to avoid round-trip precision loss.
        let rate = t.sample_rate as u32;
        let total = if t.total_frames > 0 {
            t.total_frames as u64
        } else {
            // Fallback for legacy rows without total_frames.
            t.duration_ms as u64 * rate as u64 / 1000
        };
        let start_frame = (start_ms as u64 * rate as u64 / 1000).min(total) as i64;
        let end_frame = ((end_ms as u64 * rate as u64 / 1000).max(1).min(total)) as i64;
        self.conn
            .execute(
                "UPDATE tracks SET primary_cue_ms=?1,loop_start_ms=?2,loop_end_ms=?3,\
                 loop_enabled=?4,loop_start_frame=?5,loop_end_frame=?6,loop_origin='manual',\
                 updated_at=?7 WHERE id=?8",
                rusqlite::params![
                    cue_ms,
                    start_ms,
                    end_ms,
                    enabled,
                    start_frame,
                    end_frame,
                    now_secs(),
                    id
                ],
            )
            .map_err(|e| e.to_string())?;
        self.get_track(id)?
            .ok_or_else(|| format!("track {id} vanished"))
    }

    pub fn persist_practice(&self, status: &crate::player::PlayerStatus) -> Result<(), String> {
        let _guard = self.operations.lock.lock();
        let Some(path) = status.path.as_deref() else {
            return Ok(());
        };
        let id = if let Some(id) = path.strip_prefix("embedded:") {
            id.parse::<i64>().ok()
        } else {
            self.conn
                .query_row("SELECT id FROM tracks WHERE file_path=?1", [path], |row| {
                    row.get(0)
                })
                .optional()
                .map_err(|e| e.to_string())?
        };
        let Some(id) = id else {
            return Ok(());
        };
        let Some(track) = self.get_track(id)? else {
            return Ok(());
        };
        if track.playback_path != path
            || status.total_frames == 0
            || track.duration_ms <= 0
            || track.total_frames <= 0
        {
            return Ok(());
        }
        let start = (status.loop_start_frame as u128 * track.duration_ms as u128
            / status.total_frames as u128) as i64;
        let end = (status.loop_end_frame as u128 * track.duration_ms as u128
            / status.total_frames as u128) as i64;
        let start = start.clamp(0, track.duration_ms.saturating_sub(1));
        let end = end.clamp(start + 1, track.duration_ms.max(start + 1));
        let original_start = (status.loop_start_frame as u128 * track.total_frames.max(0) as u128
            / status.total_frames as u128) as i64;
        let original_end = (status.loop_end_frame as u128 * track.total_frames.max(0) as u128
            / status.total_frames as u128) as i64;
        self.conn
            .execute(
                "UPDATE tracks SET loop_start_frame=?1,loop_end_frame=?2,loop_start_ms=?3,loop_end_ms=?4,loop_enabled=?5,loop_origin='manual',updated_at=?6 WHERE id=?7",
                rusqlite::params![original_start, original_end, start, end, status.loop_enabled, now_secs(), id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn update_bpm(
        &self,
        id: i64,
        bpm: f64,
        confidence: Option<f64>,
        manual: bool,
    ) -> Result<Track, String> {
        let _guard = self.operations.lock.lock();
        if !(20.0..=300.0).contains(&bpm) {
            return Err("bpm outside 20–300".to_string());
        }
        self.get_track(id)?
            .ok_or_else(|| format!("track {id} not found"))?;
        let source = if manual { "manual" } else { "analyzed" };
        let transaction = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        transaction
            .execute(
                "UPDATE tracks SET bpm=?1,bpm_confidence=?2,bpm_source=?3,updated_at=?4 \
                 WHERE id=?5",
                rusqlite::params![bpm, confidence, source, now_secs(), id],
            )
            .map_err(|e| e.to_string())?;
        if manual {
            transaction
                .execute(
                    "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,'1')",
                    [format!("pending-manual-bpm:{id}")],
                )
                .map_err(|e| e.to_string())?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        self.get_track(id)?
            .ok_or_else(|| format!("track {id} vanished"))
    }

    /// Delete one catalog track and its library-managed audio copy. Remove a
    /// managed SWF/EXE copy only when the final track referencing it is removed.
    pub fn remove_track(&self, id: i64) -> Result<bool, String> {
        self.remove_track_with_files(id, true)
    }

    /// Remove a track from the catalog, optionally deleting library-owned files.
    pub fn remove_track_with_files(&self, id: i64, delete_files: bool) -> Result<bool, String> {
        let _guard = self.operations.lock.lock();
        let Some(track) = self.get_track(id)? else {
            return Ok(false);
        };
        if !delete_files {
            return self
                .conn
                .execute("DELETE FROM tracks WHERE id=?1", [id])
                .map(|changed| changed == 1)
                .map_err(|error| error.to_string());
        }
        let remaining: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM tracks WHERE source_hash=?1 AND id<>?2",
                rusqlite::params![track.source_hash, id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        let last_group_track = remaining == 0 && track.source_type != "custom";
        let file_path = PathBuf::from(&track.file_path);
        let embedded = track.audio_storage == "embedded";
        let embedded_directory = if last_group_track && embedded {
            Some(self.group_cover_directory(&track.source_hash)?)
        } else {
            None
        };
        let mut candidates = if embedded {
            Vec::new()
        } else {
            vec![file_path.clone()]
        };
        if last_group_track {
            if let Some(directory) = &embedded_directory {
                candidates.push(directory.join("cover.jpg"));
            } else if let Some(directory) = file_path.parent() {
                candidates.push(directory.join("cover.jpg"));
            }
            if let Some(source) = self.managed_container_path_for_track(&track)? {
                let references: i64 = self
                    .conn
                    .query_row(
                        "SELECT COUNT(*) FROM tracks WHERE source_path=?1 AND id<>?2",
                        rusqlite::params![track.source_path, id],
                        |row| row.get(0),
                    )
                    .map_err(|error| error.to_string())?;
                if references == 0 {
                    candidates.push(source);
                }
            }
        }
        let quarantined = self.quarantine_files(&candidates)?;
        let changed = match self.conn.execute("DELETE FROM tracks WHERE id=?1", [id]) {
            Ok(changed) => changed,
            Err(error) => {
                if let Some(quarantined) = &quarantined {
                    self.restore_quarantined(quarantined)?;
                }
                return Err(error.to_string());
            }
        };
        if changed != 1 {
            if let Some(quarantined) = &quarantined {
                self.restore_quarantined(quarantined)?;
            }
            return Ok(false);
        }
        if let Some(quarantined) = quarantined {
            self.purge_quarantined(quarantined)?;
        }
        if last_group_track {
            if let Some(directory) = embedded_directory {
                let _ = std::fs::remove_dir(directory);
            } else if file_path.starts_with(&self.root) {
                if let Some(directory) = file_path.parent() {
                    let _ = std::fs::remove_dir(directory);
                }
            }
        }
        Ok(true)
    }

    pub fn set_favorite(&self, id: i64, favorite: bool) -> Result<Track, String> {
        let changed = self
            .conn
            .execute(
                "UPDATE tracks SET favorite=?1,updated_at=?2 WHERE id=?3",
                rusqlite::params![favorite, now_secs(), id],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("track {id} not found"));
        }
        self.get_track(id)?
            .ok_or_else(|| format!("track {id} vanished"))
    }

    pub fn update_metadata(
        &self,
        id: i64,
        title: &str,
        bpm: Option<f64>,
        tags: &str,
        confirm_manual_bpm: bool,
    ) -> Result<Track, String> {
        let _guard = self.operations.lock.lock();
        let title = sanitize_name(title);
        if let Some(bpm) = bpm {
            if !(20.0..=300.0).contains(&bpm) {
                return Err("bpm outside 20–300".to_string());
            }
        }
        let tags = tags
            .split(',')
            .map(sanitize_name)
            .filter(|tag| tag != "untitled")
            .collect::<Vec<_>>()
            .join(", ");
        let transaction = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        let changed = transaction
            .execute(
                "UPDATE tracks SET title=?1,bpm=CASE WHEN ?5 THEN ?2 ELSE bpm END,\
             bpm_source=CASE WHEN ?5 THEN 'manual' ELSE bpm_source END,\
             bpm_confidence=CASE WHEN ?5 THEN NULL ELSE bpm_confidence END,\
             tags=?3,updated_at=?4 WHERE id=?6",
                rusqlite::params![
                    title,
                    bpm,
                    tags,
                    now_secs(),
                    confirm_manual_bpm && bpm.is_some(),
                    id
                ],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("track {id} not found"));
        }
        if confirm_manual_bpm && bpm.is_some() {
            transaction
                .execute(
                    "INSERT OR REPLACE INTO settings(key,value) VALUES(?1,'1')",
                    [format!("pending-manual-bpm:{id}")],
                )
                .map_err(|e| e.to_string())?;
        }
        transaction.commit().map_err(|e| e.to_string())?;
        self.get_track(id)?
            .ok_or_else(|| format!("track {id} vanished"))
    }

    pub fn mark_played(&self, id: i64) -> Result<(), String> {
        let changed = self
            .conn
            .execute(
                "UPDATE tracks SET last_played_at=?1 WHERE id=?2",
                rusqlite::params![now_secs(), id],
            )
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("track {id} not found"));
        }
        Ok(())
    }

    /// Copy selected audio to a user-owned directory. Never overwrite or move a source.
    pub fn export_tracks(&self, ids: &[i64], destination: &Path) -> Result<usize, String> {
        if ids.is_empty() {
            return Err("select at least one loop to export".to_string());
        }
        let destination = destination
            .canonicalize()
            .map_err(|e| format!("cannot use export folder: {e}"))?;
        if !destination.is_dir() {
            return Err("export destination is not a folder".to_string());
        }
        let mut exported = 0;
        for id in ids {
            let track = self
                .get_track(*id)?
                .ok_or_else(|| format!("track {id} not found"))?;
            let (source, embedded_wav, extension) = if track.audio_storage == "embedded" {
                let source_path = self.managed_source_path_for_track(&track)?;
                let buffer = decode_embedded_sound_file(
                    &source_path.to_string_lossy(),
                    &track.source_type,
                    u16::try_from(track.source_sound_id)
                        .map_err(|_| "embedded sound ID is invalid".to_string())?,
                    &track.source_hash,
                )?;
                (
                    None,
                    Some(Self::loop_buffer_to_wav(&buffer)),
                    "wav".to_string(),
                )
            } else {
                let source = self.managed_audio_path_for_track(*id)?;
                if !source.is_file() {
                    return Err(format!("audio for '{}' is missing", track.title));
                }
                let extension = source
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("wav")
                    .to_string();
                (Some(source), None, extension)
            };
            let stem = sanitize_name(&track.title);
            let mut suffix = 1usize;
            loop {
                let name = if suffix == 1 {
                    format!("{stem}.{extension}")
                } else {
                    format!("{stem} ({suffix}).{extension}")
                };
                let target = destination.join(name);
                let result = if let Some(bytes) = embedded_wav.as_deref() {
                    write_bytes_noclobber(bytes, &target)
                } else {
                    copy_file_noclobber(
                        source.as_deref().expect("extracted source exists"),
                        &target,
                    )
                };
                match result {
                    Ok(()) => {
                        exported += 1;
                        break;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        suffix += 1;
                        if suffix > 10_000 {
                            return Err(format!("too many files named '{stem}' in export folder"));
                        }
                    }
                    Err(error) => return Err(format!("cannot export '{}': {error}", track.title)),
                }
            }
        }
        Ok(exported)
    }

    pub fn convert_wav_to_mp3_320(&self, id: i64) -> Result<Track, String> {
        let _guard = self.operations.lock.lock();
        const MAX_SOURCE_BYTES: u64 = 512 * 1024 * 1024;
        let track = self
            .get_track(id)?
            .ok_or_else(|| format!("track {id} not found"))?;
        let stored_path = PathBuf::from(&track.file_path);
        let stored_metadata = std::fs::symlink_metadata(&stored_path)
            .map_err(|error| format!("cannot inspect WAV: {error}"))?;
        if stored_metadata.file_type().is_symlink() {
            return Err("cannot convert a symlinked WAV library entry".to_string());
        }
        let source_path = self.managed_audio_path_for_track(id)?;
        if !source_path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"))
        {
            return Err("only WAV library audio can be converted to MP3".to_string());
        }
        let source_size = std::fs::metadata(&source_path)
            .map_err(|error| format!("cannot inspect WAV: {error}"))?
            .len();
        if source_size == 0 || source_size > MAX_SOURCE_BYTES {
            return Err("WAV is empty or exceeds the 512 MiB conversion limit".to_string());
        }
        let source_bytes = crate::bounded_io::read(&source_path, MAX_SOURCE_BYTES)?;
        let source_buffer = crate::player::decode_bytes(&source_bytes)?;
        if source_buffer.duration_ms() > crate::player::MAX_DURATION_MS {
            return Err(format!(
                "WAV exceeds the {} minute conversion limit",
                crate::audio::MAX_DURATION_MINUTES
            ));
        }
        let mut metadata = serato::read_audio_file(&source_path)?.metadata;
        metadata.bpm = track.bpm.or(metadata.bpm);
        ensure_default_serato_cue(&mut metadata);
        let mp3_bytes = crate::audio_conversion::wav_pcm_to_mp3_320(&source_buffer)?;

        let parent = source_path
            .parent()
            .ok_or_else(|| "WAV has no parent directory".to_string())?;
        let stem = source_path
            .file_stem()
            .and_then(|name| name.to_str())
            .map(sanitize_name)
            .unwrap_or_else(|| "loop".to_string());
        let mut destination = parent.join(format!("{stem}.mp3"));
        for suffix in 2..=10_000 {
            if !destination.exists() {
                break;
            }
            destination = parent.join(format!("{stem} ({suffix}).mp3"));
        }
        if destination.exists() {
            return Err(format!("too many MP3 files named '{stem}' in this looper"));
        }
        let destination = self.atomic_write(&destination, &mp3_bytes)?;

        let conversion_result = (|| -> Result<crate::player::LoopBuffer, String> {
            // Copy all WAV ID3 frames first, so saved Serato loops and unrelated
            // markers are present for the normal MP3 marker writer to preserve.
            serato::copy_wav_id3_metadata_to_mp3(&source_path, &destination)?;
            serato::write_audio_file(
                &destination,
                &metadata,
                track.duration_ms.max(source_buffer.duration_ms() as i64),
            )?;
            let bytes = std::fs::read(&destination)
                .map_err(|error| format!("cannot verify converted MP3: {error}"))?;
            let converted = crate::player::decode_bytes(&bytes)
                .map_err(|error| format!("converted MP3 failed validation: {error}"))?;
            if converted.frames() == 0 || converted.channels > 2 {
                return Err("converted MP3 has an unsupported audio layout".to_string());
            }
            let roundtrip = serato::read_audio_file(&destination)?.metadata;
            if roundtrip.cues != metadata.cues || roundtrip.loops != metadata.loops {
                return Err(
                    "converted MP3 did not preserve Serato CUEs and saved loops".to_string()
                );
            }
            Ok(converted)
        })();
        let converted = match conversion_result {
            Ok(buffer) => buffer,
            Err(error) => {
                let _ = std::fs::remove_file(&destination);
                return Err(error);
            }
        };

        let duration_ms = match i64::try_from(converted.duration_ms()) {
            Ok(duration) => duration,
            Err(_) => {
                let _ = std::fs::remove_file(&destination);
                return Err("converted MP3 duration is out of range".to_string());
            }
        };
        if duration_ms <= 0 {
            let _ = std::fs::remove_file(&destination);
            return Err("converted MP3 has no playable duration".to_string());
        }
        let loop_start_ms = track.loop_start_ms.clamp(0, duration_ms - 1);
        let loop_end_ms = track.loop_end_ms.clamp(loop_start_ms + 1, duration_ms);
        let total_frames = converted.frames() as i64;
        let loop_start_frame = (loop_start_ms as u128 * converted.rate as u128 / 1000)
            .min(total_frames.saturating_sub(1) as u128) as i64;
        let loop_end_frame = (loop_end_ms as u128 * converted.rate as u128 / 1000)
            .clamp((loop_start_frame + 1) as u128, total_frames as u128)
            as i64;
        let destination_string = match destination.to_str() {
            Some(path) => path.to_string(),
            None => {
                let _ = std::fs::remove_file(&destination);
                return Err("non-UTF8 MP3 path".to_string());
            }
        };

        let quarantined = match self.quarantine_files(std::slice::from_ref(&source_path)) {
            Ok(Some(files)) => files,
            Ok(None) => {
                let _ = std::fs::remove_file(&destination);
                return Err("source WAV disappeared during conversion".to_string());
            }
            Err(error) => {
                let _ = std::fs::remove_file(&destination);
                return Err(error);
            }
        };
        let update = self.conn.execute(
            "UPDATE tracks SET file_path=?1,codec='mp3',sample_rate=?2,channels=?3,\
             duration_ms=?4,total_frames=?5,loop_start_ms=?6,loop_end_ms=?7,\
             loop_start_frame=?8,loop_end_frame=?9,updated_at=?10 \
             WHERE id=?11 AND file_path=?12",
            rusqlite::params![
                destination_string,
                converted.rate as i64,
                converted.channels as i64,
                duration_ms,
                total_frames,
                loop_start_ms,
                loop_end_ms,
                loop_start_frame,
                loop_end_frame,
                now_secs(),
                id,
                track.file_path
            ],
        );
        let changed = match update {
            Ok(changed) => changed,
            Err(error) => {
                self.restore_quarantined(&quarantined)?;
                let _ = std::fs::remove_file(&destination);
                return Err(format!("cannot update converted track: {error}"));
            }
        };
        if changed != 1 {
            self.restore_quarantined(&quarantined)?;
            let _ = std::fs::remove_file(&destination);
            return Err(format!("track {id} changed during conversion"));
        }
        self.purge_quarantined(quarantined)?;
        self.get_track(id)?
            .ok_or_else(|| format!("converted track {id} vanished"))
    }

    fn group_tracks(&self, source_hash: &str) -> Result<Vec<Track>, String> {
        let tracks: Vec<_> = self
            .query_tracks(None, Some(source_hash))?
            .into_iter()
            .filter(|track| track.source_hash == source_hash)
            .collect();
        if tracks.is_empty() {
            return Err("looper group not found".to_string());
        }
        Ok(tracks)
    }

    pub fn group_directory(&self, source_hash: &str) -> Result<PathBuf, String> {
        self.group_directory_for(&self.first_group_track(source_hash)?)
    }

    fn first_group_track(&self, source_hash: &str) -> Result<GroupLocation, String> {
        self.conn
            .query_row(
                "SELECT file_path, audio_storage, source_type, source_managed \
                 FROM tracks WHERE source_hash=?1 ORDER BY id LIMIT 1",
                [source_hash],
                |row| {
                    Ok(GroupLocation {
                        file_path: PathBuf::from(row.get::<_, String>(0)?),
                        embedded: row.get::<_, String>(1)? == "embedded",
                        source_type: row.get(2)?,
                        source_managed: row.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "looper group not found".into())
    }

    fn group_directory_for(&self, track: &GroupLocation) -> Result<PathBuf, String> {
        if track.embedded
            && matches!(track.source_type.as_str(), "swf" | "exe")
            && !track.source_managed
        {
            return track
                .file_path
                .parent()
                .ok_or("source has no parent directory")?
                .canonicalize()
                .map_err(|error| format!("looper source folder is missing: {error}"));
        }
        let root = self
            .root
            .canonicalize()
            .map_err(|e| format!("cannot resolve library root: {e}"))?;
        let dir = track
            .file_path
            .parent()
            .ok_or("track has no parent directory")?;
        let canonical = dir
            .canonicalize()
            .map_err(|e| format!("looper folder is missing: {e}"))?;
        if !canonical.starts_with(&root) {
            return Err("looper folder is outside the library".to_string());
        }
        Ok(canonical)
    }

    fn group_cover_directory(&self, source_hash: &str) -> Result<PathBuf, String> {
        let track = self.first_group_track(source_hash)?;
        if !track.embedded {
            return self.group_directory_for(&track);
        }
        let directory = self.cache_directory(&[
            ".olooper-cache",
            "looper-covers",
            &sha256_hex(source_hash.as_bytes()),
        ])?;
        Ok(directory)
    }

    /// Save one normalized looper cover beside its extracted audio files.
    /// Existing covers are kept so re-imports do not replace a user's choice.
    pub fn save_group_cover(&self, source_hash: &str, bytes: &[u8]) -> Result<bool, String> {
        let normalized = normalize_cover(bytes)?;
        let directory = self.group_cover_directory(source_hash)?;
        let destination = directory.join("cover.jpg");
        if destination.exists() {
            return Ok(false);
        }
        self.atomic_write(&destination, &normalized)?;
        Ok(true)
    }

    /// Return a small local cover as a data URL for the webview UI.
    pub fn group_cover_data_url(&self, source_hash: &str) -> Result<Option<String>, String> {
        use base64::Engine as _;
        Ok(self.group_cover_bytes(source_hash)?.map(|bytes| {
            format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            )
        }))
    }

    /// Read a stored looper cover within the library's size and path limits.
    pub fn group_cover_bytes(&self, source_hash: &str) -> Result<Option<Vec<u8>>, String> {
        const MAX_STORED_COVER_BYTES: u64 = 2 * 1024 * 1024;
        let directory = self.group_cover_directory(source_hash)?;
        let path = directory.join("cover.jpg");
        if !path.is_file() {
            return Ok(None);
        }
        let root = self
            .root
            .canonicalize()
            .map_err(|error| format!("cannot resolve library root: {error}"))?;
        let path = path
            .canonicalize()
            .map_err(|error| format!("cannot resolve cover: {error}"))?;
        if !path.starts_with(root) {
            return Err("cover path escapes the library".to_string());
        }
        let metadata = std::fs::metadata(&path).map_err(|error| error.to_string())?;
        if metadata.len() > MAX_STORED_COVER_BYTES {
            return Err("stored cover exceeds the size limit".to_string());
        }
        crate::bounded_io::read(path, MAX_STORED_COVER_BYTES).map(Some)
    }

    /// Fetch artwork from an already-open catalog on a background reader.
    pub fn read_group_cover(root: &Path, source_hash: &str) -> Result<Option<Vec<u8>>, String> {
        let conn = Connection::open_with_flags(
            root.join("olooper.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|error| error.to_string())?;
        let reader = Self {
            conn,
            root: root.to_path_buf(),
            operations: operations::acquire(root)?,
        };
        reader.group_cover_bytes(source_hash)
    }

    /// Move only validated, library-owned files into a temporary directory so
    /// a failed SQLite deletion can restore them without data loss.
    fn quarantine_files(&self, candidates: &[PathBuf]) -> Result<Option<QuarantinedFiles>, String> {
        let root = self
            .root
            .canonicalize()
            .map_err(|error| format!("cannot resolve library root: {error}"))?;
        let mut seen = HashSet::new();
        let mut safe_files = Vec::new();
        for candidate in candidates {
            if !seen.insert(candidate.clone()) {
                continue;
            }
            let metadata = match std::fs::symlink_metadata(candidate) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(format!("cannot inspect library file: {error}")),
            };
            let file_type = metadata.file_type();
            if !file_type.is_file() && !file_type.is_symlink() {
                return Err("refusing to delete a non-file library entry".to_string());
            }
            let parent = candidate
                .parent()
                .ok_or_else(|| "library file has no parent directory".to_string())?
                .canonicalize()
                .map_err(|error| format!("cannot resolve library file parent: {error}"))?;
            if !parent.starts_with(&root) {
                return Err("refusing to delete a file outside the library".to_string());
            }
            safe_files.push(candidate.clone());
        }
        if safe_files.is_empty() {
            return Ok(None);
        }

        let directory = loop {
            let sequence = NEXT_DELETE_QUARANTINE.fetch_add(1, Ordering::Relaxed);
            let candidate = root.join(format!(".olooper-trash-{}-{sequence}", std::process::id()));
            match std::fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(format!("cannot prepare audio deletion: {error}")),
            }
        };
        let mut moved = Vec::with_capacity(safe_files.len());
        let manifest = QuarantinedFiles {
            directory: directory.clone(),
            moved: safe_files
                .iter()
                .enumerate()
                .map(|(index, original)| {
                    (original.clone(), directory.join(format!("asset-{index}")))
                })
                .collect(),
        };
        self.write_quarantine_manifest(&manifest)?;
        for (index, original) in safe_files.into_iter().enumerate() {
            let quarantined = directory.join(format!("asset-{index}"));
            if let Err(error) = crate::fs_ops::rename_noreplace(&original, &quarantined) {
                let files = QuarantinedFiles {
                    directory: directory.clone(),
                    moved,
                };
                let restore_error = self.restore_quarantined(&files).err();
                return Err(match restore_error {
                    Some(restore_error) => format!(
                        "cannot stage library file for deletion: {error}; restore failed: {restore_error}"
                    ),
                    None => format!("cannot stage library file for deletion: {error}"),
                });
            }
            moved.push((original, quarantined));
            recovery::sync_directory(&directory)?;
            recovery::sync_directory(
                moved
                    .last()
                    .unwrap()
                    .0
                    .parent()
                    .ok_or("invalid library path")?,
            )?;
        }
        Ok(Some(QuarantinedFiles { directory, moved }))
    }

    fn restore_quarantined(&self, files: &QuarantinedFiles) -> Result<(), String> {
        for (original, quarantined) in files.moved.iter().rev() {
            crate::fs_ops::rename_noreplace(quarantined, original)
                .map_err(|error| format!("cannot restore {}: {error}", original.display()))?;
        }
        std::fs::remove_file(files.directory.join("manifest.json")).map_err(|e| e.to_string())?;
        std::fs::remove_dir(&files.directory).map_err(|error| error.to_string())
    }

    fn purge_quarantined(&self, files: QuarantinedFiles) -> Result<(), String> {
        recovery::remove_quarantine(&files.directory, &files.moved).map_err(|error| {
            format!(
                "catalog entry was removed but staged audio could not be deleted at {}: {error}",
                files.directory.display()
            )
        })
    }

    /// Rename the derived-audio folder and its catalog label. Source files stay untouched.
    pub fn rename_looper(&self, source_hash: &str, new_name: &str) -> Result<(), String> {
        let _guard = self.operations.lock.lock();
        let tracks = self.group_tracks(source_hash)?;
        if tracks[0].source_type == "custom" {
            return Err("custom loops cannot be renamed as a group".to_string());
        }
        let new_name = sanitize_name(new_name);
        if tracks[0].audio_storage == "embedded" {
            let old_name = &tracks[0].looper_name;
            self.conn
                .execute(
                    "UPDATE tracks SET looper_name=?1,title=REPLACE(title,?2,?1),updated_at=?3 \
                     WHERE source_hash=?4",
                    rusqlite::params![new_name, old_name, now_secs(), source_hash],
                )
                .map_err(|error| error.to_string())?;
            return Ok(());
        }
        // Validate through the canonical path, but keep the stored lexical path
        // for the filesystem rename and SQL prefix update. On macOS `/var` may
        // canonicalize to `/private/var`, while file_path rows retain `/var`.
        self.group_directory(source_hash)?;
        let old_dir = PathBuf::from(&tracks[0].file_path)
            .parent()
            .ok_or("track has no parent directory")?
            .to_path_buf();
        let new_dir = self.root.join(&new_name);
        if old_dir == new_dir {
            return Ok(());
        }
        if new_dir.exists() {
            return Err("a looper folder with that name already exists".to_string());
        }
        std::fs::rename(&old_dir, &new_dir)
            .map_err(|e| format!("cannot rename looper folder: {e}"))?;
        let old_prefix = old_dir.to_string_lossy();
        let new_prefix = new_dir.to_string_lossy();
        let old_name = &tracks[0].looper_name;
        let result = self.conn.execute(
            "UPDATE tracks SET looper_name=?1,file_path=REPLACE(file_path,?2,?3),\
             title=REPLACE(title,?4,?5),updated_at=?6 WHERE source_hash=?7",
            rusqlite::params![
                new_name,
                old_prefix,
                new_prefix,
                old_name,
                new_name,
                now_secs(),
                source_hash
            ],
        );
        if let Err(error) = result {
            let _ = std::fs::rename(&new_dir, &old_dir);
            return Err(error.to_string());
        }
        Ok(())
    }

    /// Remove a looper's catalog rows, derived audio, cover, and unreferenced
    /// library-owned SWF/EXE copies. Original files outside the library remain.
    pub fn remove_looper(&self, source_hash: &str) -> Result<usize, String> {
        self.remove_looper_with_files(source_hash, true)
    }

    /// Remove a looper from the catalog, optionally deleting library-owned files.
    pub fn remove_looper_with_files(
        &self,
        source_hash: &str,
        delete_files: bool,
    ) -> Result<usize, String> {
        let _guard = self.operations.lock.lock();
        let tracks = self.group_tracks(source_hash)?;
        if tracks[0].source_type == "custom" {
            return Err("custom audio tracks cannot be removed as a looper group".to_string());
        }
        if !delete_files {
            return self
                .conn
                .execute("DELETE FROM tracks WHERE source_hash=?1", [source_hash])
                .map_err(|error| error.to_string());
        }
        let embedded = tracks[0].audio_storage == "embedded";
        let embedded_directory = if embedded {
            Some(self.group_cover_directory(source_hash)?)
        } else {
            None
        };
        let mut candidates = Vec::new();
        let mut audio_directories = HashSet::new();
        for track in &tracks {
            if track.audio_storage == "extracted" {
                candidates.push(PathBuf::from(&track.file_path));
                if let Some(parent) = Path::new(&track.file_path).parent() {
                    candidates.push(parent.join("cover.jpg"));
                    audio_directories.insert(parent.to_path_buf());
                }
            } else {
                candidates.push(self.group_cover_directory(source_hash)?.join("cover.jpg"));
            }
        }
        for track in &tracks {
            let Some(source) = self.managed_container_path_for_track(track)? else {
                continue;
            };
            let references: i64 = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM tracks WHERE source_path=?1 AND source_hash<>?2",
                    rusqlite::params![track.source_path, source_hash],
                    |row| row.get(0),
                )
                .map_err(|error| error.to_string())?;
            if references == 0 {
                candidates.push(source);
            }
        }
        let quarantined = self.quarantine_files(&candidates)?;
        let n = match self
            .conn
            .execute("DELETE FROM tracks WHERE source_hash=?1", [source_hash])
        {
            Ok(n) => n,
            Err(error) => {
                if let Some(quarantined) = &quarantined {
                    self.restore_quarantined(quarantined)?;
                }
                return Err(error.to_string());
            }
        };
        if n == 0 {
            if let Some(quarantined) = &quarantined {
                self.restore_quarantined(quarantined)?;
            }
            return Err("looper group not found".to_string());
        }
        if let Some(quarantined) = quarantined {
            self.purge_quarantined(quarantined)?;
        }
        // Remove only empty, real directories inside the library. Unknown
        // files, symlinks, shared folders and the library root must survive.
        if let Ok(root) = self.root.canonicalize() {
            for directory in audio_directories {
                if std::fs::symlink_metadata(&directory)
                    .is_ok_and(|metadata| metadata.file_type().is_dir())
                    && directory
                        .canonicalize()
                        .is_ok_and(|path| path != root && path.starts_with(&root))
                {
                    let _ = std::fs::remove_dir(directory);
                }
            }
        }
        if embedded {
            if let Some(directory) = embedded_directory {
                let _ = std::fs::remove_dir(directory);
            }
        }
        Ok(n)
    }

    // --- Audio-file CUEs ---

    fn get_legacy_loop_slots(&self, track_id: i64) -> Result<Vec<LoopSlot>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id,track_id,slot,label,cue_ms,loop_start_ms,loop_end_ms,enabled \
                 FROM loop_slots WHERE track_id=?1 ORDER BY slot",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([track_id], |r| {
                Ok(LoopSlot {
                    id: r.get(0)?,
                    track_id: r.get(1)?,
                    slot: r.get(2)?,
                    label: r.get(3)?,
                    cue_ms: r.get(4)?,
                    loop_start_ms: r.get(5)?,
                    loop_end_ms: r.get(6)?,
                    enabled: r.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    fn audio_path_for_track(&self, track_id: i64) -> Result<(Track, PathBuf), String> {
        let track = self
            .get_track(track_id)?
            .ok_or_else(|| format!("track {track_id} not found"))?;
        if track.audio_storage != "extracted" {
            return Err("source-backed audio has no Serato audio file".to_string());
        }
        let path = self.confine(Path::new(&track.file_path))?;
        let canonical_path = path
            .canonicalize()
            .map_err(|error| format!("cannot resolve library audio file: {error}"))?;
        let canonical_root = self
            .root
            .canonicalize()
            .map_err(|error| format!("cannot resolve library root: {error}"))?;
        if !canonical_path.starts_with(&canonical_root) {
            return Err("CUE and loop metadata is confined to library-managed audio".to_string());
        }
        Ok((track, canonical_path))
    }

    /// Read markers from the audio file on every track open. For pre-file-tag
    /// libraries, migrate old SQLite slots to the file once, then discard them.
    pub fn get_serato_metadata(&self, track_id: i64) -> Result<SeratoMetadata, String> {
        let _guard = self.operations.lock.lock();
        let track = self
            .get_track(track_id)?
            .ok_or_else(|| format!("track {track_id} not found"))?;
        if track.audio_storage == "embedded" {
            return Ok(SeratoMetadata {
                cues: vec![SeratoCue {
                    slot: 1,
                    label: cue_label_for_slot(1),
                    position_ms: 0,
                }],
                loops: Vec::new(),
                bpm: track.bpm,
            });
        }
        let (track, path) = self.audio_path_for_track(track_id)?;
        let mut read = serato::read_audio_file(&path)?;
        // A pending manual confirmation outranks a stale on-disk TBPM, even
        // when a read/CUE operation interleaves before the explicit sync.
        let pending_manual = self.pending_manual_bpm(track_id)?;
        if pending_manual {
            read.metadata.bpm = track.bpm;
        }
        let legacy_slots = self.get_legacy_loop_slots(track_id)?;
        if !read.markers_present && !legacy_slots.is_empty() {
            let mut migrated = SeratoMetadata {
                bpm: read.metadata.bpm,
                ..SeratoMetadata::default()
            };
            for old in legacy_slots.iter().filter(|slot| slot.enabled) {
                if (0..=track.duration_ms).contains(&old.cue_ms) {
                    migrated.cues.push(SeratoCue {
                        slot: old.slot,
                        label: old.label.clone(),
                        position_ms: old.cue_ms,
                    });
                }
            }
            serato::write_audio_file(&path, &migrated, track.duration_ms)?;
            self.clear_legacy_loop_slots(track_id)?;
            read = serato::read_audio_file(&path)?;
        } else if read.markers_present && !legacy_slots.is_empty() {
            // Audio tags win over stale private database copies.
            self.clear_legacy_loop_slots(track_id)?;
        }

        if read.needs_wave_id3_normalization {
            // Migrate SQLite slots first: normalizing an empty ID3 chunk writes
            // default markers, which would otherwise hide legacy CUEs.
            serato::write_audio_file(&path, &read.metadata, track.duration_ms)?;
            read = serato::read_audio_file(&path)?;
        }

        read.metadata
            .cues
            .retain(|cue| (0..=track.duration_ms).contains(&cue.position_ms));
        read.metadata.loops.retain(|saved| {
            saved.start_ms >= 0
                && saved.end_ms > saved.start_ms
                && saved.end_ms <= track.duration_ms
                && saved.end_ms <= 0x00ff_ffff
        });
        let defaults_added = ensure_default_serato_cue(&mut read.metadata);
        if defaults_added {
            serato::write_audio_file(&path, &read.metadata, track.duration_ms)?;
            read = serato::read_audio_file(&path)?;
        }
        if pending_manual {
            read.metadata.bpm = track.bpm;
        } else if let Some(bpm) = read.metadata.bpm {
            if track.bpm != Some(bpm) {
                self.conn
                    .execute(
                        "UPDATE tracks SET bpm=?1,bpm_confidence=NULL,bpm_source='serato',updated_at=?2 WHERE id=?3",
                        rusqlite::params![bpm, now_secs(), track_id],
                    )
                    .map_err(|error| format!("cannot update BPM from audio tags: {error}"))?;
            }
        } else {
            read.metadata.bpm = track.bpm;
        }
        Ok(read.metadata)
    }

    pub fn serato_metadata_snapshot(
        &self,
        track_id: i64,
        cue: Option<(i64, Option<i64>)>,
    ) -> Result<SeratoMetadataSnapshot, String> {
        let _guard = self.operations.lock.lock();
        let mut metadata = if let Some((slot, position)) = cue {
            self.set_serato_cue(track_id, slot, position)?
        } else {
            self.get_serato_metadata(track_id)?
        };
        let track = self.get_track(track_id)?.ok_or("Track disappeared")?;
        metadata.bpm = track.bpm;
        Ok(SeratoMetadataSnapshot {
            metadata,
            bpm_source: track.bpm_source,
            bpm_confidence: track.bpm_confidence,
        })
    }

    fn clear_legacy_loop_slots(&self, track_id: i64) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM loop_slots WHERE track_id=?1", [track_id])
            .map_err(|error| format!("cannot clear migrated CUE database rows: {error}"))?;
        Ok(())
    }

    fn pending_manual_bpm(&self, id: i64) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT 1 FROM settings WHERE key=?1 AND EXISTS(SELECT 1 FROM tracks WHERE id=?2 AND bpm_source='manual')",
                rusqlite::params![format!("pending-manual-bpm:{id}"), id],
                |_| Ok(()),
            )
            .optional()
            .map(|value| value.is_some())
            .map_err(|e| e.to_string())
    }

    fn save_serato_metadata(
        &self,
        track_id: i64,
        mut metadata: SeratoMetadata,
    ) -> Result<SeratoMetadata, String> {
        let (track, path) = self.audio_path_for_track(track_id)?;
        // CUE edits preserve file-authored BPM, but never promote an automatic
        // catalog estimate into a protected file tag.
        metadata.bpm = if self.pending_manual_bpm(track_id)? {
            track.bpm
        } else {
            serato::read_audio_file(&path)?.metadata.bpm
        };
        serato::write_audio_file(&path, &metadata, track.duration_ms)?;
        self.clear_legacy_loop_slots(track_id)?;
        self.conn
            .execute(
                "DELETE FROM settings WHERE key=?1",
                [format!("pending-manual-bpm:{track_id}")],
            )
            .map_err(|e| e.to_string())?;
        Ok(serato::read_audio_file(&path)?.metadata)
    }

    pub fn set_serato_cue(
        &self,
        track_id: i64,
        slot: i64,
        position_ms: Option<i64>,
    ) -> Result<SeratoMetadata, String> {
        let _guard = self.operations.lock.lock();
        if !(1..=4).contains(&slot) {
            return Err("CUE slot must be between 1 and 4".to_string());
        }
        let track = self
            .get_track(track_id)?
            .ok_or_else(|| format!("track {track_id} not found"))?;
        if track.audio_storage == "embedded" {
            if slot != 1 || position_ms.is_some_and(|position| position != 0) {
                return Err("source-backed audio only has the fixed CUE 1 at the start".to_string());
            }
            return self.get_serato_metadata(track_id);
        }
        let mut metadata = self.get_serato_metadata(track_id)?;
        metadata.cues.retain(|cue| cue.slot != slot);
        let position_ms = if slot == 1 { Some(0) } else { position_ms };
        if let Some(position_ms) = position_ms {
            let duration = self
                .get_track(track_id)?
                .ok_or_else(|| format!("track {track_id} not found"))?
                .duration_ms;
            if !(0..=duration).contains(&position_ms) {
                return Err("CUE position is outside the track".to_string());
            }
            metadata.cues.push(SeratoCue {
                slot,
                label: cue_label_for_slot(slot),
                position_ms,
            });
            metadata.cues.sort_by_key(|cue| cue.slot);
        }
        self.save_serato_metadata(track_id, metadata)
    }

    pub fn sync_serato_metadata(&self, track_id: i64) -> Result<(), String> {
        let _guard = self.operations.lock.lock();
        let track = self
            .get_track(track_id)?
            .ok_or_else(|| format!("track {track_id} not found"))?;
        if track.audio_storage != "extracted" {
            return Err("source-backed audio does not support Serato tag syncing".to_string());
        }
        let (track, path) = self.audio_path_for_track(track_id)?;
        let mut metadata = serato::read_audio_file(&path)?.metadata;
        metadata
            .cues
            .retain(|cue| (0..=track.duration_ms).contains(&cue.position_ms));
        metadata.loops.retain(|saved| {
            saved.start_ms >= 0
                && saved.end_ms > saved.start_ms
                && saved.end_ms <= track.duration_ms
                && saved.end_ms <= 0x00ff_ffff
        });
        ensure_default_serato_cue(&mut metadata);
        if track.bpm_source.as_deref() == Some("manual") {
            metadata.bpm = track.bpm;
        }
        serato::write_audio_file(&path, &metadata, track.duration_ms)?;
        self.conn
            .execute(
                "DELETE FROM settings WHERE key=?1",
                [format!("pending-manual-bpm:{track_id}")],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Ensure `path` resolves inside the library root (after canonicalize).
    fn confine(&self, path: &Path) -> Result<PathBuf, String> {
        let root = self
            .root
            .canonicalize()
            .map_err(|e| format!("cannot resolve library root: {e}"))?;
        // The file may not exist yet (tmp name): canonicalize its parent.
        let parent = path.parent().ok_or("bad destination path")?;
        let canon_parent = parent
            .canonicalize()
            .map_err(|e| format!("cannot resolve destination: {e}"))?;
        if !canon_parent.starts_with(&root) {
            return Err("destination escapes the library".to_string());
        }
        Ok(canon_parent.join(path.file_name().ok_or("bad file name")?))
    }

    /// Write frames atomically: tmp in same dir → validate → rename.
    /// Returns the final path. Cleans the tmp file on any failure.
    fn atomic_write(&self, dest: &Path, frames: &[u8]) -> Result<PathBuf, String> {
        let dest = self.confine(dest)?;
        let parent = dest.parent().ok_or("bad destination path")?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)
            .map_err(|e| format!("cannot create temporary audio: {e}"))?;
        use std::io::{Read, Seek, SeekFrom, Write};
        tmp.write_all(frames)
            .and_then(|_| tmp.as_file_mut().sync_all())
            .and_then(|_| tmp.seek(SeekFrom::Start(0)).map(|_| ()))
            .map_err(|e| format!("write failed: {e}"))?;
        let mut back = [0u8; 64 * 1024];
        for chunk in frames.chunks(back.len()) {
            tmp.read_exact(&mut back[..chunk.len()])
                .map_err(|e| format!("verify failed: {e}"))?;
            if &back[..chunk.len()] != chunk {
                return Err("verify failed: bytes differ".into());
            }
        }
        tmp.persist_noclobber(&dest)
            .map_err(|e| format!("rename failed: {e}"))?;
        Ok(dest)
    }

    /// Persist extracted sounds: files under `<looper>/` + rows.
    /// Idempotent on `(source_hash, source_sound_id)`.
    ///
    /// Decode, file writes and SQLite operations remain ordered on the import
    /// worker. Larger tempo analyses may share correlation work with a thread.
    #[allow(clippy::too_many_arguments)]
    pub fn import_sounds(
        &self,
        looper: &str,
        source_type: &str,
        source_path: &str,
        source_hash: &str,
        exe_offset: Option<i64>,
        exe_length: Option<i64>,
        sounds: &[Sound],
    ) -> Result<ImportReport, String> {
        self.import_sounds_with_progress(
            looper,
            source_type,
            source_path,
            source_hash,
            exe_offset,
            exe_length,
            sounds,
            |_, _, _| Ok(()),
        )
        .map_err(|(_, e)| e)
    }

    /// Encode a `LoopBuffer` as a minimal PCM16 WAV byte vector.
    fn loop_buffer_to_wav(buf: &crate::player::LoopBuffer) -> Vec<u8> {
        let channels = buf.channels as u32;
        let rate = buf.rate;
        let byte_align = channels * 2;
        let byte_rate = rate * byte_align;
        let data_bytes = (buf.samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + buf.samples.len() * 2);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&(channels as u16).to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&(byte_align as u16).to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for s in &buf.samples {
            wav.extend_from_slice(&s.to_le_bytes());
        }
        wav
    }

    /// Decode MP3 bytes, trim to `[seek_samples, seek_samples + sample_count)`,
    /// and return the trimmed `LoopBuffer` plus its WAV byte encoding.
    /// Returns `None` when seek_samples and sample_count are both zero (no trim
    /// needed) or when the declared range is invalid.
    fn trim_mp3_gapless(
        buf: &crate::player::LoopBuffer,
        seek_samples: i16,
        sample_count: u32,
    ) -> Option<(crate::player::LoopBuffer, Vec<u8>)> {
        let trimmed = Self::trim_mp3_buffer(buf, seek_samples, sample_count)?;
        let wav = Self::loop_buffer_to_wav(&trimmed);
        Some((trimmed, wav))
    }

    fn trim_mp3_buffer(
        buf: &crate::player::LoopBuffer,
        seek_samples: i16,
        sample_count: u32,
    ) -> Option<crate::player::LoopBuffer> {
        crate::decode::trim_mp3_buffer(buf, seek_samples, sample_count)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn import_sounds_with_progress<F>(
        &self,
        looper: &str,
        source_type: &str,
        source_path: &str,
        source_hash: &str,
        exe_offset: Option<i64>,
        exe_length: Option<i64>,
        sounds: &[Sound],
        progress: F,
    ) -> Result<ImportReport, (ImportReport, String)>
    where
        F: FnMut(&str, usize, usize) -> Result<(), String>,
    {
        self.import_sounds_with_cover_and_progress(
            looper,
            source_type,
            source_path,
            source_hash,
            exe_offset,
            exe_length,
            sounds,
            None,
            progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn import_sounds_with_cover_and_progress<F>(
        &self,
        looper: &str,
        source_type: &str,
        source_path: &str,
        source_hash: &str,
        exe_offset: Option<i64>,
        exe_length: Option<i64>,
        sounds: &[Sound],
        cover_image: Option<&[u8]>,
        progress: F,
    ) -> Result<ImportReport, (ImportReport, String)>
    where
        F: FnMut(&str, usize, usize) -> Result<(), String>,
    {
        self.import_sounds_with_cover_and_progress_mode(
            looper,
            source_type,
            source_path,
            source_hash,
            exe_offset,
            exe_length,
            sounds,
            cover_image,
            true,
            matches!(source_type, "swf" | "exe"),
            progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn import_embedded_sounds_with_cover_and_progress<F>(
        &self,
        looper: &str,
        source_type: &str,
        source_path: &str,
        source_hash: &str,
        source_managed: bool,
        exe_offset: Option<i64>,
        exe_length: Option<i64>,
        sounds: &[Sound],
        cover_image: Option<&[u8]>,
        progress: F,
    ) -> Result<ImportReport, (ImportReport, String)>
    where
        F: FnMut(&str, usize, usize) -> Result<(), String>,
    {
        self.import_sounds_with_cover_and_progress_mode(
            looper,
            source_type,
            source_path,
            source_hash,
            exe_offset,
            exe_length,
            sounds,
            cover_image,
            false,
            source_managed,
            progress,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn import_sounds_with_cover_and_progress_mode<F>(
        &self,
        looper: &str,
        source_type: &str,
        source_path: &str,
        source_hash: &str,
        exe_offset: Option<i64>,
        exe_length: Option<i64>,
        sounds: &[Sound],
        cover_image: Option<&[u8]>,
        extract_audio: bool,
        source_managed: bool,
        mut progress: F,
    ) -> Result<ImportReport, (ImportReport, String)>
    where
        F: FnMut(&str, usize, usize) -> Result<(), String>,
    {
        if sounds.is_empty() {
            return Err((
                ImportReport {
                    looper: looper.to_string(),
                    added: 0,
                    already_there: 0,
                    failed: vec![],
                    track_ids: vec![],
                },
                "no extractable sounds".to_string(),
            ));
        }
        let (artist_tag, album_tag) = looper_audio_tags(looper);
        let looper = sanitize_name(looper);
        let known_group_path: Option<String> = self
            .conn
            .query_row(
                "SELECT file_path FROM tracks WHERE source_hash=?1 LIMIT 1",
                [source_hash],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| {
                (
                    ImportReport {
                        looper: looper.clone(),
                        added: 0,
                        already_there: 0,
                        failed: vec![],
                        track_ids: vec![],
                    },
                    error.to_string(),
                )
            })?;
        let existing_group = known_group_path.is_some();
        let dir = if !extract_audio {
            self.root.clone()
        } else if let Some(path) = known_group_path {
            PathBuf::from(path)
                .parent()
                .ok_or_else(|| {
                    (
                        ImportReport {
                            looper: looper.clone(),
                            added: 0,
                            already_there: 0,
                            failed: vec![],
                            track_ids: vec![],
                        },
                        "existing group track has no parent directory".to_string(),
                    )
                })?
                .to_path_buf()
        } else {
            self.root
                .join(extracted_group_directory_name(&looper, source_hash))
        };
        if !existing_group {
            std::fs::create_dir_all(&dir).map_err(|error| {
                (
                    ImportReport {
                        looper: looper.clone(),
                        added: 0,
                        already_there: 0,
                        failed: vec![],
                        track_ids: vec![],
                    },
                    format!("cannot create looper dir: {error}"),
                )
            })?;
        }
        self.confine(&dir.join(".olooper-import-probe"))
            .map_err(|error| {
                (
                    ImportReport {
                        looper: looper.clone(),
                        added: 0,
                        already_there: 0,
                        failed: vec![],
                        track_ids: vec![],
                    },
                    error,
                )
            })?;
        std::fs::create_dir_all(&dir).map_err(|e| {
            let partial = ImportReport {
                looper: looper.clone(),
                added: 0,
                already_there: 0,
                failed: vec![],
                track_ids: vec![],
            };
            (partial, format!("cannot create looper dir: {e}"))
        })?;

        let mut added = 0;
        let mut already_there = 0;
        let mut failed = Vec::new();
        let mut track_ids = Vec::new();
        let make_partial = |looper: &str,
                            added: usize,
                            already_there: usize,
                            failed: Vec<FailedSound>,
                            track_ids: Vec<i64>| {
            ImportReport {
                looper: looper.to_string(),
                added,
                already_there,
                failed,
                track_ids,
            }
        };
        let total = sounds.len();
        // Prepare one sound at a time to bound PCM and staging memory.
        let workers = 1;

        // BPM analysis can share its envelope across threads. Decode and commit
        // individual sounds in source order on the import worker.
        // Keep the counters outside the unwind boundary so a decoder or callback
        // panic cannot erase the last completed items from the terminal report.
        let import_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || -> Result<(), (ImportReport, String)> {
                for batch_start in (0..total).step_by(workers) {
                    let batch_end = (batch_start + workers).min(total);
                    let batch_len = batch_end - batch_start;
                    let mut known_ids = vec![None; batch_len];
                    let mut prepared: Vec<Option<Result<PreparedSound, String>>> =
                        std::iter::repeat_with(|| None).take(batch_len).collect();
                    let mut decode_indices = Vec::new();

                    for (slot, index) in (batch_start..batch_end).enumerate() {
                        let sound = &sounds[index];
                        let known: Option<i64> = self
                            .conn
                            .query_row(
                                "SELECT id FROM tracks WHERE source_hash=?1 AND source_sound_id=?2",
                                rusqlite::params![source_hash, sound.id as i64],
                                |row| row.get(0),
                            )
                            .optional()
                            .map_err(|error| {
                                (
                                    make_partial(
                                        &looper,
                                        added,
                                        already_there,
                                        failed.clone(),
                                        track_ids.clone(),
                                    ),
                                    error.to_string(),
                                )
                            })?;
                        if let Some(id) = known {
                            known_ids[slot] = Some(id);
                        } else if sound.frames.is_empty() {
                            prepared[slot] = Some(Err("unsupported or empty sound".to_string()));
                        } else {
                            progress("extracting", index + 1, total).map_err(|error| {
                                (
                                    make_partial(
                                        &looper,
                                        added,
                                        already_there,
                                        failed.clone(),
                                        track_ids.clone(),
                                    ),
                                    error,
                                )
                            })?;
                            decode_indices.push((slot, index));
                        }
                    }

                    let decoded_batch: Vec<_> = decode_indices
                        .into_iter()
                        .map(|(slot, index)| {
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    crate::check_cancelled()?;
                                    prepare_sound(&sounds[index], extract_audio)
                                }))
                                .unwrap_or_else(|_| Err("audio decode worker panicked".into()));
                            (slot, result)
                        })
                        .collect();
                    for (slot, result) in decoded_batch {
                        prepared[slot] = Some(result);
                    }

                    for (slot, index) in (batch_start..batch_end).enumerate() {
                        let sound = &sounds[index];
                        if let Some(id) = known_ids[slot] {
                            already_there += 1;
                            track_ids.push(id);
                            continue;
                        }
                        let item = match prepared[slot]
                            .take()
                            .unwrap_or_else(|| Err("audio was not prepared".to_string()))
                        {
                            Ok(item) => item,
                            Err(reason) => {
                                failed.push(FailedSound {
                                    id: sound.id as i64,
                                    reason,
                                });
                                continue;
                            }
                        };
                        let current = index + 1;
                        progress("adjusting BPM", current, total).map_err(|error| {
                            (
                                make_partial(
                                    &looper,
                                    added,
                                    already_there,
                                    failed.clone(),
                                    track_ids.clone(),
                                ),
                                error,
                            )
                        })?;
                        progress("adjusting loops", current, total).map_err(|error| {
                            (
                                make_partial(
                                    &looper,
                                    added,
                                    already_there,
                                    failed.clone(),
                                    track_ids.clone(),
                                ),
                                error,
                            )
                        })?;
                        let final_path = if extract_audio {
                            let dest = dir.join(format!(
                                "{:02}_{}.{}",
                                index + 1,
                                sound.id,
                                item.file_codec
                            ));
                            self.atomic_write(&dest, &item.file_bytes)
                                .map_err(|error| {
                                    (
                                        make_partial(
                                            &looper,
                                            added,
                                            already_there,
                                            failed.clone(),
                                            track_ids.clone(),
                                        ),
                                        error,
                                    )
                                })?
                        } else {
                            PathBuf::from(source_path)
                        };
                        if extract_audio {
                            if let Err(reason) = serato::write_extracted_audio_tags(
                                &final_path,
                                artist_tag.as_deref(),
                                &album_tag,
                                cover_image,
                            ) {
                                let _ = std::fs::remove_file(&final_path);
                                failed.push(FailedSound {
                                    id: sound.id as i64,
                                    reason,
                                });
                                continue;
                            }
                        }
                        let title = format!("{:02} · {}", index + 1, looper);
                        // No catalog insertion has started yet. Clean up the
                        // staged copy on both cancellation and callback panic;
                        // after insertion begins, a panic may have committed it.
                        let before_insert =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                progress("inserting in library", current, total)
                            }));
                        match before_insert {
                            Ok(Ok(())) => {}
                            result => {
                                if extract_audio {
                                    let _ = std::fs::remove_file(&final_path);
                                }
                                match result {
                                    Ok(Err(error)) => {
                                        return Err((
                                            make_partial(
                                                &looper,
                                                added,
                                                already_there,
                                                failed.clone(),
                                                track_ids.clone(),
                                            ),
                                            error,
                                        ))
                                    }
                                    Err(panic) => std::panic::resume_unwind(panic),
                                    Ok(Ok(())) => unreachable!(),
                                }
                            }
                        }
                        let audio_storage = if extract_audio {
                            "extracted"
                        } else {
                            "embedded"
                        };
                        match self.add_track_with_storage(
                            &title,
                            &looper,
                            &final_path,
                            source_type,
                            source_path,
                            source_hash,
                            sound.id as i64,
                            exe_offset,
                            exe_length,
                            &item.file_codec,
                            &item.buffer,
                            0,
                            0,
                            audio_storage,
                            source_managed,
                        ) {
                            Ok((id, true)) => {
                                // The track was committed by add_track_with_storage;
                                // account for it before any fallible BPM update.
                                added += 1;
                                track_ids.push(id);
                                if let Some(estimate) = item.estimate {
                                    self.update_bpm(
                                        id,
                                        estimate.bpm,
                                        Some(estimate.confidence),
                                        false,
                                    )
                                    .map_err(|error| {
                                        (
                                            make_partial(
                                                &looper,
                                                added,
                                                already_there,
                                                failed.clone(),
                                                track_ids.clone(),
                                            ),
                                            error,
                                        )
                                    })?;
                                }
                            }
                            Ok((id, false)) => {
                                if extract_audio {
                                    let _ = std::fs::remove_file(&final_path);
                                }
                                already_there += 1;
                                track_ids.push(id);
                            }
                            Err(error) => {
                                if extract_audio {
                                    let _ = std::fs::remove_file(&final_path);
                                }
                                return Err((
                                    make_partial(
                                        &looper,
                                        added,
                                        already_there,
                                        failed.clone(),
                                        track_ids.clone(),
                                    ),
                                    error,
                                ));
                            }
                        }
                    }
                }
                Ok(())
            },
        ));
        match import_result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                return Err((
                    make_partial(&looper, added, already_there, failed, track_ids),
                    "import worker failed unexpectedly; the current item may already be in the library".into(),
                ));
            }
        }
        if added == 0 && already_there == 0 {
            if extract_audio {
                let _ = std::fs::remove_dir(&dir); // don't leave empty audio dirs
            }
            return Err((
                make_partial(&looper, 0, 0, failed, track_ids),
                "no sounds could be imported".to_string(),
            ));
        }
        Ok(ImportReport {
            looper,
            added,
            already_there,
            failed,
            track_ids,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomReport {
    pub file: String,
    pub added: bool,
    pub track_id: Option<i64>,
    pub bpm: Option<f64>,
    pub bpm_confidence: Option<f64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TablistImportCount {
    pub source_path: String,
    pub tracks: usize,
}

impl Library {
    /// Import user audio files: validate → copy into `Custom Loops/` →
    /// BPM estimate → row. Per-file results; never touches originals.
    pub fn import_custom(&self, paths: &[String]) -> Vec<CustomReport> {
        paths.iter().map(|p| self.import_one_custom(p)).collect()
    }

    /// Import one user audio file: validate → copy into `Custom Loops/` →
    /// BPM estimate → row. Never touches the original. Public so the
    /// background import worker can report progress per file.
    pub fn import_one_custom(&self, path: &str) -> CustomReport {
        let fail = |reason: String| CustomReport {
            file: path.to_string(),
            added: false,
            track_id: None,
            bpm: None,
            bpm_confidence: None,
            error: Some(reason),
        };
        let src = Path::new(path);
        let data = match crate::bounded_io::read(src, 512 * 1024 * 1024) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        // Decode validates the container; the buffer also feeds BPM + row metadata.
        let buf = match crate::player::decode_bytes(&data) {
            Ok(b) => b,
            Err(e) => return fail(e),
        };
        let hash = sha256_hex(&data);
        if let Ok(Some(id)) = self
            .conn
            .query_row(
                "SELECT id FROM tracks WHERE source_hash=?1 AND source_sound_id=0",
                rusqlite::params![hash],
                |r| r.get(0),
            )
            .optional()
        {
            return CustomReport {
                file: path.to_string(),
                added: false,
                track_id: Some(id),
                bpm: None,
                bpm_confidence: None,
                error: Some("already in library".to_string()),
            };
        }
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("loop");
        let ext = src
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("wav")
            .to_lowercase();
        let codec = ext.clone();
        let dir = self.root.join("Custom Loops");
        let mut dest = dir.join(format!("{}.{}", sanitize_name(stem), ext));
        // Collision-safe: never overwrite a different file.
        let mut n = 2;
        while dest.exists() {
            dest = dir.join(format!("{} ({}).{}", sanitize_name(stem), n, ext));
            n += 1;
        }
        let final_path = match self.atomic_write(&dest, &data) {
            Ok(p) => p,
            Err(e) => return fail(e),
        };
        let estimate = estimate(&buf);
        let title = dest
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("loop")
            .to_string();
        match self.add_track(
            &title,
            "Custom Loops",
            &final_path,
            "custom",
            path,
            &hash,
            0,
            None,
            None,
            &codec,
            &buf,
            0,
            0,
        ) {
            Ok((id, true)) => {
                if let Some(e) = &estimate {
                    let _ = self.update_bpm(id, e.bpm, Some(e.confidence), false);
                }
                CustomReport {
                    file: path.to_string(),
                    added: true,
                    track_id: Some(id),
                    bpm: estimate.as_ref().map(|e| e.bpm),
                    bpm_confidence: estimate.as_ref().map(|e| e.confidence),
                    error: None,
                }
            }
            Ok((id, false)) => {
                let _ = std::fs::remove_file(&final_path);
                CustomReport {
                    file: path.to_string(),
                    added: false,
                    track_id: Some(id),
                    bpm: None,
                    bpm_confidence: None,
                    error: Some("already in library".to_string()),
                }
            }
            Err(e) => {
                let _ = std::fs::remove_file(&final_path);
                fail(e)
            }
        }
    }

    /// Persist one pre-looped Tablist audio file under its looper group.
    /// The whole audio file remains the loop region; published BPM is retained.
    // The import boundary deliberately mirrors the remote track DTO.
    #[allow(clippy::too_many_arguments)]
    pub fn import_tablist_track(
        &self,
        looper_name: &str,
        source_hash: &str,
        source_url: &str,
        remote_id: &str,
        title: &str,
        extension: &str,
        data: &[u8],
        bpm: Option<f64>,
    ) -> CustomReport {
        let fail = |reason: String| CustomReport {
            file: title.to_string(),
            added: false,
            track_id: None,
            bpm,
            bpm_confidence: None,
            error: Some(reason),
        };
        if data.is_empty() || data.len() > 512 * 1024 * 1024 {
            return fail("Tablist audio is empty or exceeds the 512 MiB limit".to_string());
        }
        let extension = extension.to_ascii_lowercase();
        if !matches!(
            extension.as_str(),
            "wav" | "mp3" | "ogg" | "flac" | "m4a" | "aac" | "audio"
        ) {
            return fail("Tablist returned an unsupported audio format".to_string());
        }
        let buf = match crate::player::decode_bytes(data) {
            Ok(buffer) => buffer,
            Err(error) => return fail(format!("'{}' is not playable audio: {error}", title)),
        };
        let remote_hash = Sha256::digest(remote_id.as_bytes());
        let mut sound_id =
            (u64::from_be_bytes(remote_hash[..8].try_into().unwrap()) & i64::MAX as u64) as i64;
        if sound_id == 0 {
            sound_id = 1;
        }
        let existing: Result<Option<i64>, _> = self
            .conn
            .query_row(
                "SELECT id FROM tracks WHERE source_hash=?1 AND source_sound_id=?2",
                rusqlite::params![source_hash, sound_id],
                |row| row.get(0),
            )
            .optional();
        match existing {
            Ok(Some(id)) => {
                return CustomReport {
                    file: title.to_string(),
                    added: false,
                    track_id: Some(id),
                    bpm,
                    bpm_confidence: None,
                    error: Some("already in library".to_string()),
                }
            }
            Ok(None) => {}
            Err(error) => return fail(error.to_string()),
        }

        let requested_name = sanitize_name(looper_name);
        let known_group: Result<Option<String>, _> = self
            .conn
            .query_row(
                "SELECT looper_name FROM tracks WHERE source_hash=?1 LIMIT 1",
                [source_hash],
                |row| row.get(0),
            )
            .optional();
        let is_new_group = known_group.as_ref().is_ok_and(|group| group.is_none());
        let mut looper_name = match known_group {
            Ok(Some(name)) => name,
            Ok(None) => requested_name.clone(),
            Err(error) => return fail(error.to_string()),
        };
        if is_new_group {
            let mut suffix = 2;
            loop {
                let directory = self.root.join(&looper_name);
                let owner: Result<Option<String>, _> = self
                    .conn
                    .query_row(
                        "SELECT source_hash FROM tracks WHERE looper_name=?1 LIMIT 1",
                        [&looper_name],
                        |row| row.get(0),
                    )
                    .optional();
                match owner {
                    Ok(Some(hash)) if hash == source_hash => break,
                    Ok(None) if !directory.exists() => break,
                    Ok(Some(_)) | Ok(None) => {
                        looper_name = format!("{} ({suffix})", requested_name);
                        suffix += 1;
                        if suffix > 10_000 {
                            return fail("too many Tablist looper name collisions".to_string());
                        }
                    }
                    Err(error) => return fail(error.to_string()),
                }
            }
        }
        let title = sanitize_name(title);
        let directory = self.root.join(&looper_name);
        if let Err(error) = std::fs::create_dir_all(&directory) {
            return fail(format!("cannot create Tablist looper folder: {error}"));
        }
        let mut destination = directory.join(format!("{title}.{extension}"));
        let mut suffix = 2;
        while destination.exists() {
            destination = directory.join(format!("{title} ({suffix}).{extension}"));
            suffix += 1;
        }
        let final_path = match self.atomic_write(&destination, data) {
            Ok(path) => path,
            Err(error) => return fail(error),
        };
        let (id, added) = match self.add_track(
            &title,
            &looper_name,
            &final_path,
            "tablist",
            source_url,
            source_hash,
            sound_id,
            None,
            None,
            &extension,
            &buf,
            0,
            0,
        ) {
            Ok(result) => result,
            Err(error) => {
                let _ = std::fs::remove_file(&final_path);
                return fail(error);
            }
        };
        if !added {
            let _ = std::fs::remove_file(&final_path);
            return CustomReport {
                file: title,
                added: false,
                track_id: Some(id),
                bpm,
                bpm_confidence: None,
                error: Some("already in library".to_string()),
            };
        }
        let estimate = if bpm.is_none() {
            estimate_with_context(&buf, crate::analysis::TempoContext::PerfectLoop4_4)
        } else {
            None
        };
        let (effective_bpm, confidence) = match bpm {
            Some(bpm) => (Some(bpm), None),
            None => (
                estimate.as_ref().map(|estimate| estimate.bpm),
                estimate.as_ref().map(|estimate| estimate.confidence),
            ),
        };
        if let Some(bpm) = effective_bpm {
            if let Err(error) = self.update_bpm(id, bpm, confidence, false) {
                return fail(error);
            }
        }
        CustomReport {
            file: title,
            added: true,
            track_id: Some(id),
            bpm: effective_bpm,
            bpm_confidence: confidence,
            error: None,
        }
    }
}

struct PreparedSound {
    buffer: crate::player::LoopBuffer,
    file_bytes: Vec<u8>,
    file_codec: String,
    estimate: Option<crate::analysis::BpmEstimate>,
}

fn prepare_sound(sound: &Sound, extract_audio: bool) -> Result<PreparedSound, String> {
    let buffer = crate::player::decode_bytes(&sound.frames)?;
    if !extract_audio {
        let buffer = if sound.codec == "mp3" {
            Library::trim_mp3_buffer(&buffer, sound.seek_samples, sound.sample_count)
                .unwrap_or(buffer)
        } else {
            buffer
        };
        let estimate =
            estimate_with_context(&buffer, crate::analysis::TempoContext::PerfectLoop4_4);
        return Ok(PreparedSound {
            buffer,
            file_bytes: Vec::new(),
            file_codec: sound.codec.clone(),
            estimate,
        });
    }
    let (buffer, file_bytes, file_codec) =
        if sound.codec == "mp3" && (sound.seek_samples > 0 || sound.sample_count > 0) {
            if let Some((trimmed, wav)) =
                Library::trim_mp3_gapless(&buffer, sound.seek_samples, sound.sample_count)
            {
                (trimmed, wav, "wav".to_string())
            } else {
                (buffer, sound.frames.clone(), sound.codec.clone())
            }
        } else {
            (buffer, sound.frames.clone(), sound.codec.clone())
        };
    let estimate = estimate_with_context(&buffer, crate::analysis::TempoContext::PerfectLoop4_4);
    Ok(PreparedSound {
        buffer,
        file_bytes,
        file_codec,
        estimate,
    })
}

const MAX_COVER_INPUT_BYTES: usize = 10 * 1024 * 1024;

fn normalize_cover(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.is_empty() || bytes.len() > MAX_COVER_INPUT_BYTES {
        return Err("cover is empty or exceeds the 10 MiB limit".to_string());
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("cannot detect cover image format: {error}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(crate::memory::working_budget(128 * 1024 * 1024) as u64);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|error| format!("cannot decode cover image: {error}"))?;
    let thumbnail = image.thumbnail(512, 512);
    let mut normalized = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut normalized, 84)
        .encode_image(&thumbnail)
        .map_err(|error| format!("cannot encode cover thumbnail: {error}"))?;
    Ok(normalized)
}

fn migrate(conn: &Connection) -> Result<(), String> {
    let v: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if v > SCHEMA_VERSION {
        return Err(format!(
            "database schema v{v} is newer than supported v{SCHEMA_VERSION}"
        ));
    }
    if v == 0 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE tracks(
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               title TEXT NOT NULL,
               file_path TEXT NOT NULL,
               source_type TEXT NOT NULL,
               source_path TEXT NOT NULL,
               source_hash TEXT NOT NULL,
               source_sound_id INTEGER NOT NULL DEFAULT 0,
               exe_offset INTEGER,
               exe_length INTEGER,
               codec TEXT NOT NULL,
               sample_rate INTEGER,
               channels INTEGER,
               duration_ms INTEGER NOT NULL,
               seek_samples INTEGER NOT NULL DEFAULT 0,
               trimmed_leading INTEGER NOT NULL DEFAULT 0,
               bpm REAL,
               bpm_confidence REAL,
               bpm_source TEXT,
               primary_cue_ms INTEGER NOT NULL DEFAULT 0,
               loop_start_ms INTEGER NOT NULL DEFAULT 0,
               loop_end_ms INTEGER NOT NULL DEFAULT 0,
               loop_enabled INTEGER NOT NULL DEFAULT 1,
               imported_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL,
               UNIQUE(source_hash, source_sound_id));
             CREATE INDEX idx_tracks_path ON tracks(file_path);
             PRAGMA user_version = 1;
             COMMIT;",
        )
        .map_err(|e| format!("migration 0→1 failed: {e}"))?;
    }
    if v < 2 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE IF NOT EXISTS loop_slots(
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
               slot INTEGER NOT NULL CHECK (slot BETWEEN 1 AND 4),
               label TEXT NOT NULL DEFAULT 'A',
               cue_ms INTEGER NOT NULL DEFAULT 0,
               loop_start_ms INTEGER NOT NULL DEFAULT 0,
               loop_end_ms INTEGER NOT NULL DEFAULT 0,
               enabled INTEGER NOT NULL DEFAULT 0,
               UNIQUE(track_id, slot));
             PRAGMA user_version = 2;
             COMMIT;",
        )
        .map_err(|e| format!("migration 1→2 failed: {e}"))?;
    }
    if v < 3 {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE tracks ADD COLUMN looper_name TEXT NOT NULL DEFAULT 'Imported Looper';
             PRAGMA user_version = 3;
             COMMIT;",
        )
        .map_err(|e| format!("migration 2→3 failed: {e}"))?;
        let mut stmt = conn
            .prepare("SELECT id,source_type,source_path FROM tracks")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let rows = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for (id, source_type, source_path) in rows {
            let name = if source_type == "custom" {
                "Custom Loops".to_string()
            } else {
                Path::new(&source_path)
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .map(sanitize_name)
                    .unwrap_or_else(|| "Imported Looper".to_string())
            };
            conn.execute(
                "UPDATE tracks SET looper_name=?1 WHERE id=?2",
                rusqlite::params![name, id],
            )
            .map_err(|e| e.to_string())?;
        }
    }
    if v < 4 {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE tracks ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0;
             PRAGMA user_version = 4;
             COMMIT;",
        )
        .map_err(|e| format!("migration 3→4 failed: {e}"))?;
    }
    if v < 5 {
        conn.execute_batch("BEGIN; ALTER TABLE tracks ADD COLUMN tags TEXT NOT NULL DEFAULT ''; ALTER TABLE tracks ADD COLUMN last_played_at INTEGER; PRAGMA user_version = 5; COMMIT;")
            .map_err(|e| format!("migration 4→5 failed: {e}"))?;
    }
    if v < 6 {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE tracks ADD COLUMN loop_start_frame INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE tracks ADD COLUMN loop_end_frame INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE tracks ADD COLUMN loop_origin TEXT NOT NULL DEFAULT 'manual';
             ALTER TABLE tracks ADD COLUMN loop_quality REAL NOT NULL DEFAULT 1.0;
             ALTER TABLE tracks ADD COLUMN loop_needs_review INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE tracks ADD COLUMN total_frames INTEGER NOT NULL DEFAULT 0;
             PRAGMA user_version = 6;
             COMMIT;",
        )
        .map_err(|e| format!("migration 5→6 failed: {e}"))?;
        // Backfill total_frames from duration_ms and sample_rate for existing rows.
        conn.execute_batch(
            "UPDATE tracks SET total_frames = duration_ms * sample_rate / 1000 WHERE total_frames = 0;",
        )
        .map_err(|e| format!("migration 5→6 backfill failed: {e}"))?;
    }
    if v < 7 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE playlists(
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               name TEXT NOT NULL COLLATE NOCASE UNIQUE,
               created_at INTEGER NOT NULL,
               updated_at INTEGER NOT NULL);
             CREATE TABLE playlist_tracks(
               playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
               track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
               position INTEGER NOT NULL CHECK(position >= 0),
               PRIMARY KEY(playlist_id,track_id),
               UNIQUE(playlist_id,position));
             CREATE INDEX idx_playlist_tracks_track ON playlist_tracks(track_id);
             PRAGMA user_version = 7;
             COMMIT;",
        )
        .map_err(|e| format!("migration 6→7 failed: {e}"))?;
    }
    if v < 8 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE looper_order(
               source_hash TEXT PRIMARY KEY,
               position INTEGER NOT NULL UNIQUE CHECK(position >= 0));
             PRAGMA user_version = 8;
             COMMIT;",
        )
        .map_err(|e| format!("migration 7→8 failed: {e}"))?;
    }
    if v < 9 {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE tracks ADD COLUMN audio_storage TEXT NOT NULL DEFAULT 'extracted'
               CHECK(audio_storage IN ('extracted','embedded'));
             PRAGMA user_version = 9;
             COMMIT;",
        )
        .map_err(|e| format!("migration 8→9 failed: {e}"))?;
    }
    if v < 10 {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE tracks ADD COLUMN source_managed INTEGER NOT NULL DEFAULT 1
               CHECK(source_managed IN (0,1));
             UPDATE tracks SET source_managed=0 WHERE source_type NOT IN ('swf','exe');
             PRAGMA user_version = 10;
             COMMIT;",
        )
        .map_err(|e| format!("migration 9→10 failed: {e}"))?;
    }
    if v < 11 {
        conn.execute_batch(
            "BEGIN;
             CREATE TABLE linked_folders(
               id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL UNIQUE,
               extract_audio INTEGER NOT NULL, copy_source INTEGER NOT NULL,
               device_id TEXT);
             CREATE TABLE linked_folder_sources(
               folder_id INTEGER NOT NULL REFERENCES linked_folders(id) ON DELETE CASCADE,
               source_hash TEXT NOT NULL, complete INTEGER NOT NULL DEFAULT 0,
               PRIMARY KEY(folder_id,source_hash));
             PRAGMA user_version = 11;
             COMMIT;",
        )
        .map_err(|e| format!("migration 10→11 failed: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
pub(crate) mod tests;
