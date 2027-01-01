//! Separate preferences for the experimental frontend; never modify Tauri data.
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_BYTES: u64 = 128 * 1024;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayPreferences {
    pub idle_seconds: u32,
    pub waveform_height: u32,
    pub show_playlists: bool,
    pub show_library_bpm: bool,
    pub low_memory_renderer: bool,
}

impl Default for DisplayPreferences {
    fn default() -> Self {
        Self {
            idle_seconds: 60,
            waveform_height: 126,
            show_playlists: true,
            show_library_bpm: true,
            low_memory_renderer: false,
        }
    }
}

impl DisplayPreferences {
    pub fn from_values(idle_seconds: u64, waveform_height: u64) -> Result<Self, String> {
        if idle_seconds > 86_400 {
            return Err("El tiempo debe estar entre 0 y 86400 segundos".into());
        }
        if waveform_height != 0 && !(48..=300).contains(&waveform_height) {
            return Err("La altura debe ser 0 o estar entre 48 y 300 píxeles".into());
        }
        Ok(Self {
            idle_seconds: idle_seconds as u32,
            waveform_height: waveform_height as u32,
            ..Self::default()
        })
    }

    pub fn parse(value: &serde_json::Value) -> Result<Self, String> {
        let defaults = Self::default();
        let object = value
            .as_object()
            .ok_or("Preferencias de pantalla inválidas")?;
        let number = |name, default| -> Result<u64, String> {
            object.get(name).map_or(Ok(default), |v| {
                v.as_u64().ok_or_else(|| format!("{name} inválido"))
            })
        };
        let mut preferences = Self::from_values(
            number("idle_seconds", defaults.idle_seconds.into())?,
            number("waveform_height", defaults.waveform_height.into())?,
        )?;
        preferences.show_playlists = object
            .get("show_playlists")
            .map_or(Ok(true), |v| v.as_bool().ok_or("show_playlists inválido"))?;
        preferences.show_library_bpm = object
            .get("show_library_bpm")
            .map_or(Ok(true), |v| v.as_bool().ok_or("show_library_bpm inválido"))?;
        // An unknown renderer preference must not prevent startup.
        preferences.low_memory_renderer = object
            .get("low_memory_renderer")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        Ok(preferences)
    }

    pub fn json(self) -> serde_json::Value {
        serde_json::json!({
            "idle_seconds": self.idle_seconds,
            "waveform_height": self.waveform_height,
            "show_playlists": self.show_playlists,
            "show_library_bpm": self.show_library_bpm,
            "low_memory_renderer": self.low_memory_renderer,
        })
    }
}

pub fn directory() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if let Some(portable) = std::env::current_exe()
        .ok()
        .and_then(|exe| portable_directory(&exe))
    {
        return Some(portable);
    }
    #[cfg(target_os = "macos")]
    let base =
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Application Support"));
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")));
    base.map(|path| path.join("oLooper-BPM-Intel-Recuperada"))
}

#[cfg(target_os = "windows")]
pub fn portable_library() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    portable_directory(&exe)?;
    Some(exe.parent()?.join("Library"))
}

#[cfg(target_os = "windows")]
pub fn single_file_mode() -> bool {
    std::env::var_os("OLOOPER_SINGLE_FILE").as_deref() == Some(std::ffi::OsStr::new("1"))
}

#[cfg(not(target_os = "windows"))]
pub fn single_file_mode() -> bool {
    false
}

#[cfg(not(target_os = "windows"))]
pub fn portable_library() -> Option<PathBuf> {
    None
}

#[cfg(any(target_os = "windows", test))]
fn portable_directory(executable: &Path) -> Option<PathBuf> {
    let parent = executable.parent()?;
    let marker = parent.join("olooper-portable.mode");
    // Only the explicit marker enables portable preferences.
    if fs::symlink_metadata(marker).ok()?.file_type().is_file() {
        Some(parent.join("preferences"))
    } else {
        None
    }
}

pub fn read(path: &Path) -> Result<Option<serde_json::Value>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Archivo de preferencias demasiado grande".into());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| e.to_string())
}

pub fn last_library(preferences: &Path) -> Result<Option<PathBuf>, String> {
    let Some(value) = read(&preferences.join("library.json"))? else {
        return Ok(None);
    };
    let path: PathBuf = serde_json::from_value(value).map_err(|error| error.to_string())?;
    if !path.is_absolute() {
        return Err("La ruta guardada de la biblioteca no es absoluta.".into());
    }
    Ok(Some(path))
}

pub fn remember_library(preferences: &Path, root: &Path) -> Result<(), String> {
    let value = serde_json::to_value(root).map_err(|error| error.to_string())?;
    write(&preferences.join("library.json"), &value)
}

pub fn write(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Preferencias demasiado grandes".into());
    }
    let parent = path.parent().ok_or("Ruta de preferencias inválida")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temp = parent.join(format!(
        ".olooper-{}-{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        replace(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn replace(source: &Path, destination: &Path) -> std::io::Result<()> {
    fs::rename(source, destination)
}

#[cfg(windows)]
fn replace(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(source: *const u16, destination: *const u16, flags: u32) -> i32;
    }
    let source: Vec<u16> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // MOVEFILE_REPLACE_EXISTING; the temporary file is in the same directory.
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 1) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_preferences_require_explicit_marker() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("oLooper-R.exe");
        assert_eq!(portable_directory(&exe), None);
        fs::write(dir.path().join("olooper-portable.mode"), b"").unwrap();
        assert_eq!(
            portable_directory(&exe),
            Some(dir.path().join("preferences"))
        );
    }

    #[test]
    fn preferences_round_trip_and_reject_large_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prefs.json");
        assert_eq!(read(&path).unwrap(), None);
        let value = serde_json::json!({"device": "Example"});
        write(&path, &value).unwrap();
        assert_eq!(read(&path).unwrap(), Some(value));
        fs::write(&path, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert!(read(&path).is_err());
    }

    #[test]
    fn display_preferences_validate_and_round_trip() {
        let defaults = DisplayPreferences::default();
        assert_eq!(defaults.idle_seconds, 60);
        assert_eq!(
            DisplayPreferences::parse(&serde_json::json!({})).unwrap(),
            defaults
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("display.json");
        let mut hidden = DisplayPreferences::from_values(0, 0).unwrap();
        hidden.show_playlists = false;
        hidden.show_library_bpm = false;
        hidden.low_memory_renderer = true;
        write(&path, &hidden.json()).unwrap();
        assert_eq!(
            DisplayPreferences::parse(&read(&path).unwrap().unwrap()).unwrap(),
            hidden
        );
        assert!(DisplayPreferences::from_values(86_401, 126).is_err());
        assert!(DisplayPreferences::from_values(60, 47).is_err());
        assert!(DisplayPreferences::from_values(60, 301).is_err());
        assert!(DisplayPreferences::parse(&serde_json::json!({"idle_seconds": -1})).is_err());
        assert!(DisplayPreferences::parse(&serde_json::json!({"show_playlists": "no"})).is_err());
    }
}
