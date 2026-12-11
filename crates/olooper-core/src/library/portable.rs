use super::Library;
use rusqlite::OptionalExtension;
use std::path::{Component, Path, PathBuf};

const ROOT_KEY: &str = "portable_library_root_v1";
const ORIGINAL_ROOT_KEY: &str = "portable_library_original_root_v1";

#[cfg(windows)]
fn comparable(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(local) = text.strip_prefix(r"\\?\") {
        PathBuf::from(local)
    } else {
        path.to_path_buf()
    }
}

#[cfg(not(windows))]
fn comparable(path: &Path) -> PathBuf {
    path.to_path_buf()
}

fn relocated(path: &str, old: &Path, new: &Path) -> Result<Option<String>, String> {
    let path = comparable(Path::new(path));
    let old = comparable(old);
    let Ok(suffix) = path.strip_prefix(&old) else {
        return Ok(None);
    };
    if suffix
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("portable path contains invalid components".into());
    }
    let target = new.join(suffix);
    Ok(Some(
        target
            .to_str()
            .ok_or("portable path is not UTF-8")?
            .to_owned(),
    ))
}

impl Library {
    pub fn is_portable_catalog(root: &Path) -> Result<bool, String> {
        let conn = rusqlite::Connection::open_with_flags(
            root.join("olooper.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1)",
            [ROOT_KEY],
            |row| row.get(0),
        )
        .map_err(|e| e.to_string())
    }

    pub fn is_portable(&self) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1)",
                [ROOT_KEY],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    /// Opt in a newly-created, empty catalog; existing libraries are never adopted.
    pub fn enable_portable(&self) -> Result<(), String> {
        let _guard = self.operations.lock.lock();
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if count != 0 {
            return Err("portable mode requires a new, empty library".into());
        }
        let root = self.root.canonicalize().map_err(|e| e.to_string())?;
        let root = root.to_str().ok_or("portable path is not UTF-8")?;
        let original = self.root.to_str().ok_or("portable path is not UTF-8")?;
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<(), String> {
            self.conn
                .execute(
                    "INSERT INTO settings(key,value) VALUES(?1,?2)",
                    rusqlite::params![ROOT_KEY, root],
                )
                .map_err(|e| format!("cannot enable portable library: {e}"))?;
            self.conn
                .execute(
                    "INSERT INTO settings(key,value) VALUES(?1,?2)",
                    rusqlite::params![ORIGINAL_ROOT_KEY, original],
                )
                .map_err(|e| format!("cannot save portable library path: {e}"))?;
            Ok(())
        })();
        match result {
            Ok(()) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(()),
                Err(error) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    Err(error.to_string())
                }
            },
            Err(error) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }

    pub(super) fn relocate_portable(&self) -> Result<(), String> {
        let previous: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [ROOT_KEY],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(previous) = previous else {
            return Ok(());
        };
        let old = PathBuf::from(previous);
        if !old.is_absolute()
            || old.components().count() < 3
            || old.components().any(|c| matches!(c, Component::ParentDir))
        {
            return Err("invalid previous portable library root".into());
        }
        let new = self.root.canonicalize().map_err(|e| e.to_string())?;
        let old_alias: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key=?1",
                [ORIGINAL_ROOT_KEY],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let old_alias = old_alias.map(PathBuf::from).unwrap_or_else(|| old.clone());
        if !old_alias.is_absolute()
            || old_alias.components().count() < 3
            || old_alias
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err("invalid previous portable library path".into());
        }
        if old == new && old_alias == self.root {
            return Ok(());
        }
        // Quarantine manifests store absolute paths. Never guess how to recover
        // them after a move: retain them and require recovery at the old root.
        for entry in std::fs::read_dir(&new).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(".olooper-trash-")
            {
                return Err("portable library has pending recovery; restore it at its previous location first".into());
            }
        }
        let new_text = new.to_str().ok_or("portable path is not UTF-8")?;
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let result = (|| -> Result<(), String> {
            let rows = {
                let mut stmt = self
                    .conn
                    .prepare("SELECT id,file_path,source_path FROM tracks")
                    .map_err(|e| e.to_string())?;
                let values = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?;
                values
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?
            };
            for (id, file, source) in rows {
                let file = relocated(&file, &old, &new)?
                    .or(relocated(&file, &old_alias, &new)?)
                    .or(relocated(&file, &self.root, &new)?)
                    .unwrap_or(file);
                let source = relocated(&source, &old, &new)?
                    .or(relocated(&source, &old_alias, &new)?)
                    .or(relocated(&source, &self.root, &new)?)
                    .unwrap_or(source);
                self.conn
                    .execute(
                        "UPDATE tracks SET file_path=?1,source_path=?2 WHERE id=?3",
                        rusqlite::params![file, source, id],
                    )
                    .map_err(|e| e.to_string())?;
            }
            self.conn
                .execute(
                    "UPDATE settings SET value=?1 WHERE key=?2",
                    rusqlite::params![new_text, ROOT_KEY],
                )
                .map_err(|e| e.to_string())?;
            let current = self.root.to_str().ok_or("portable path is not UTF-8")?;
            self.conn.execute("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                rusqlite::params![ORIGINAL_ROOT_KEY, current]).map_err(|e| e.to_string())?;
            Ok(())
        })();
        match result {
            Ok(()) => match self.conn.execute_batch("COMMIT") {
                Ok(()) => Ok(()),
                Err(error) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    Err(error.to_string())
                }
            },
            Err(error) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relocation_only_matches_whole_paths_and_rejects_traversal() {
        let old = std::env::temp_dir().join("portable-old");
        let new = std::env::temp_dir().join("portable-new");
        let inside = old.join("Custom Loops").join("a.wav");
        assert_eq!(
            relocated(inside.to_str().unwrap(), &old, &new).unwrap(),
            Some(
                new.join("Custom Loops")
                    .join("a.wav")
                    .to_str()
                    .unwrap()
                    .to_owned()
            )
        );
        assert_eq!(
            relocated(old.with_extension("other").to_str().unwrap(), &old, &new).unwrap(),
            None
        );
        assert!(relocated(
            old.join("..").join("elsewhere").to_str().unwrap(),
            &old,
            &new
        )
        .is_err());
    }

    #[test]
    fn portable_library_relocates_owned_paths_and_preserves_external_sources() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        let library = Library::open(&old).unwrap();
        library.enable_portable().unwrap();
        let id =
            super::super::tests::add_test_looper_track(&library, &old, "beat", "portable-hash");
        let playlist = library.create_playlist("Practice").unwrap();
        library.add_track_to_playlist(playlist.id, id).unwrap();
        let external = temp.path().join("external.swf");
        std::fs::write(&external, b"external").unwrap();
        library
            .conn
            .execute(
                "UPDATE tracks SET source_path=?1 WHERE id=?2",
                rusqlite::params![external.to_str().unwrap(), id],
            )
            .unwrap();
        drop(library);
        std::fs::rename(&old, &new).unwrap();
        assert!(Library::is_portable_catalog(&new).unwrap());
        let library = Library::open(&new).unwrap();
        let track = library.get_track(id).unwrap().unwrap();
        assert_eq!(
            Path::new(&track.file_path).canonicalize().unwrap(),
            new.join("Custom Loops")
                .join("beat.wav")
                .canonicalize()
                .unwrap()
        );
        assert_eq!(Path::new(&track.source_path), external);
        assert!(track.exists);
        assert_eq!(library.list_playlists().unwrap()[0].track_ids, vec![id]);
        drop(library);
        assert_eq!(std::fs::read(external).unwrap(), b"external");
        assert!(
            Library::open(&new)
                .unwrap()
                .get_track(id)
                .unwrap()
                .unwrap()
                .exists
        );
    }

    #[test]
    fn relocation_refuses_pending_recovery_without_rewriting_catalog() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        let library = Library::open(&old).unwrap();
        library.enable_portable().unwrap();
        let id =
            super::super::tests::add_test_looper_track(&library, &old, "beat", "portable-hash");
        drop(library);
        std::fs::rename(&old, &new).unwrap();
        std::fs::create_dir(new.join(".olooper-trash-test")).unwrap();
        assert!(Library::open(&new)
            .err()
            .unwrap()
            .contains("pending recovery"));
        let conn = rusqlite::Connection::open(new.join("olooper.db")).unwrap();
        let stored: String = conn
            .query_row("SELECT file_path FROM tracks WHERE id=?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(Path::new(&stored).starts_with(&old));
    }

    #[test]
    fn portable_copied_container_moves_with_library() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        let library = Library::open(&old).unwrap();
        library.enable_portable().unwrap();
        let id =
            super::super::tests::add_test_looper_track(&library, &old, "beat", "portable-hash");
        let folder = old.join("loopersFlash");
        std::fs::create_dir(&folder).unwrap();
        let container = folder.join("beat.swf");
        std::fs::write(&container, b"source").unwrap();
        library.conn.execute(
            "UPDATE tracks SET file_path=?1,source_path=?1,audio_storage='embedded',source_managed=1 WHERE id=?2",
            rusqlite::params![container.to_str().unwrap(), id],
        ).unwrap();
        drop(library);
        std::fs::rename(&old, &new).unwrap();
        let library = Library::open(&new).unwrap();
        let track = library.get_track(id).unwrap().unwrap();
        let expected = new
            .join("loopersFlash")
            .join("beat.swf")
            .canonicalize()
            .unwrap();
        assert_eq!(
            Path::new(&track.file_path).canonicalize().unwrap(),
            expected
        );
        assert_eq!(
            Path::new(&track.source_path).canonicalize().unwrap(),
            expected
        );
        assert_eq!(track.playback_path, format!("embedded:{id}"));
        assert!(track.exists);
    }

    #[test]
    fn portable_opt_in_rejects_nonempty_catalog() {
        let temp = tempfile::tempdir().unwrap();
        let library = Library::open(temp.path()).unwrap();
        super::super::tests::add_test_looper_track(&library, temp.path(), "beat", "portable-hash");
        assert!(library.enable_portable().is_err());
        assert!(!library.is_portable().unwrap());
    }

    #[test]
    fn portable_reopens_at_an_alias_then_moves_again() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        let library = Library::open(&old).unwrap();
        library.enable_portable().unwrap();
        let id =
            super::super::tests::add_test_looper_track(&library, &old, "beat", "portable-hash");
        drop(library);
        let canonical_old = old.canonicalize().unwrap();
        let library = Library::open(&canonical_old).unwrap();
        let track = library.get_track(id).unwrap().unwrap();
        assert!(track.exists);
        drop(library);
        std::fs::rename(&old, &new).unwrap();
        let library = Library::open(&new).unwrap();
        assert!(library.get_track(id).unwrap().unwrap().exists);
    }
}
