//! Application services shared by desktop frontends without depending on Tauri.

pub mod analysis;
pub mod audio;
pub mod audio_conversion;
pub mod audio_log;
pub mod autoloop;
pub mod bounded_io;
pub mod bpm_jobs;
pub mod cancellation;
pub mod catalog;
pub mod decode;
pub mod embedded;
pub mod file_availability;
pub mod fs_ops;
pub mod import;
pub mod import_folder;
pub mod import_jobs;
pub mod library;
pub mod memory;
pub mod metronome;
pub mod midi;
pub mod player;
pub mod player_status;
pub mod practice_history;
pub mod waveform;
pub mod waveform_cache;

pub(crate) use cancellation::check_cancelled;
