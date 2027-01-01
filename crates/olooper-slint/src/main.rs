#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use olooper_core::{
    bpm_jobs::{self, BpmJobs, BpmProgress, BpmScope},
    catalog::{Playlist, Track},
    import_jobs::{self, ImportJob, ImportKind, TablistPage, TablistProvider, TablistTrack},
    library::Library,
    player,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};

slint::include_modules!();
mod bpm_batch;
#[cfg(target_os = "macos")]
mod mac_import;
#[cfg(target_os = "macos")]
mod mac_preferences;
mod midi;
mod playhead;
mod practice;
mod settings;
mod startup;
mod tablist;
mod track_view;
mod ui_updates;
use track_view::{TrackLabel, TrackLabels, TrackModel, TrackView};
use ui_updates::{UpdateSender, Wake};

const WAVEFORM_BUCKETS: usize = 4096;
const WAVEFORM_HEIGHT: u32 = 96;
const _: () = assert!(WAVEFORM_HEIGHT % 2 == 0);
const FRAME_INTERVAL: Duration = Duration::from_millis(16);
const JOB_INTERVAL: Duration = Duration::from_millis(100);
const IDLE_INTERVAL: Duration = Duration::from_millis(500);
const CUSTOM_AUDIO_GROUP: &str = "__olooper_custom_audio__";

fn poll_interval(transport_active: bool, jobs_pending: bool) -> Duration {
    match (transport_active, jobs_pending) {
        (true, _) => FRAME_INTERVAL,
        (false, true) => JOB_INTERVAL,
        (false, false) => IDLE_INTERVAL,
    }
}

fn output_selection(
    names: &[String],
    index: i32,
    channel: &str,
    rate: &str,
    buffer: &str,
) -> Result<player::OutputSelection, String> {
    let first = channel
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|n| *n > 0 && n % 2 == 1);
    let optional = |text: &str| {
        if text.trim().is_empty() || text.trim() == "0" || text.trim() == "Sistema" {
            Some(None)
        } else {
            text.trim().parse::<u32>().ok().filter(|n| *n > 0).map(Some)
        }
    };
    match (
        first,
        usize::try_from(index).ok().and_then(|i| names.get(i)),
        optional(rate),
        optional(buffer),
    ) {
        (Some(first), Some(name), Some(sample_rate), Some(buffer_frames)) => {
            Ok(player::OutputSelection {
                device_name: if name.is_empty() {
                    None
                } else {
                    Some(name.clone())
                },
                first_channel: first - 1,
                sample_rate,
                buffer_frames,
            })
        }
        _ => Err("Elige una salida, un canal impar y valores de audio válidos.".into()),
    }
}

fn output_preferences(selection: &player::OutputSelection) -> serde_json::Value {
    serde_json::json!({
        "device": selection.device_name,
        "first_channel": selection.first_channel,
        "sample_rate": selection.sample_rate,
        "buffer_frames": selection.buffer_frames,
    })
}

fn parse_output_preferences(value: &serde_json::Value) -> Option<player::OutputSelection> {
    let device_name = match &value["device"] {
        serde_json::Value::Null => None,
        serde_json::Value::String(name) if !name.is_empty() && name.len() <= 4096 => {
            Some(name.clone())
        }
        _ => return None,
    };
    let first_channel = u16::try_from(value["first_channel"].as_u64()?).ok()?;
    if first_channel % 2 != 0 {
        return None;
    }
    let number = |name: &str| match &value[name] {
        serde_json::Value::Null => Some(None),
        value => u32::try_from(value.as_u64()?)
            .ok()
            .filter(|n| *n > 0)
            .map(Some),
    };
    Some(player::OutputSelection {
        device_name,
        first_channel,
        sample_rate: number("sample_rate")?,
        buffer_frames: number("buffer_frames")?,
    })
}

fn audio_capabilities(
    devices: &[player::AudioOutputDevice],
    index: i32,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let device = if index == 0 {
        devices.iter().find(|device| device.is_default)
    } else {
        usize::try_from(index - 1).ok().and_then(|i| devices.get(i))
    };
    let pairs = device
        .map(|device| {
            (0..device.channels / 2)
                .map(|i| (i * 2 + 1).to_string())
                .collect()
        })
        .unwrap_or_default();
    let mut rates = vec!["Sistema".into()];
    let mut buffers = vec!["Sistema".into()];
    if let Some(device) = device {
        rates.extend(device.sample_rates.iter().map(u32::to_string));
        if let (Some(min), Some(max)) = (device.buffer_size_min, device.buffer_size_max) {
            buffers.extend(
                [64, 128, 256, 512, 1024, 2048, 4096]
                    .into_iter()
                    .filter(|n| *n >= min && *n <= max)
                    .map(|n| n.to_string()),
            );
        }
    }
    (pairs, rates, buffers)
}

#[derive(Default)]
struct OutputChoices {
    devices: Rc<VecModel<SharedString>>,
    pairs: Rc<VecModel<SharedString>>,
    rates: Rc<VecModel<SharedString>>,
    buffers: Rc<VecModel<SharedString>>,
    midi: Rc<VecModel<SharedString>>,
}

impl OutputChoices {
    fn attach(window: &PreferencesWindow) -> Self {
        let choices = Self::default();
        // Slint resets ComboBox selection when its model is replaced.
        window.set_devices(choices.devices.clone().into());
        window.set_pairs(choices.pairs.clone().into());
        window.set_rates(choices.rates.clone().into());
        window.set_buffers(choices.buffers.clone().into());
        window.set_outputs(choices.midi.clone().into());
        choices
    }

    fn set_audio_options(&self, pairs: Vec<String>, rates: Vec<String>, buffers: Vec<String>) {
        for (model, items) in [
            (&self.pairs, pairs),
            (&self.rates, rates),
            (&self.buffers, buffers),
        ] {
            model.set_vec(
                items
                    .into_iter()
                    .map(SharedString::from)
                    .collect::<Vec<_>>(),
            );
        }
    }
}

fn show_output_selection(
    window: &PreferencesWindow,
    choices: &OutputChoices,
    devices: &[player::AudioOutputDevice],
    selection: &player::OutputSelection,
) {
    let device_index = selection
        .device_name
        .as_ref()
        .and_then(|name| devices.iter().position(|device| &device.name == name));
    let mut labels = vec!["Predeterminada del sistema".into()];
    labels.extend(devices.iter().map(|device| {
        SharedString::from(format!("{} ({} canales)", device.name, device.channels))
    }));
    let index = match (&selection.device_name, device_index) {
        (_, Some(index)) => index + 1,
        (Some(name), None) => {
            labels.push(format!("{name} (no disponible)").into());
            labels.len() - 1
        }
        (None, None) => 0,
    };
    choices.devices.set_vec(labels);
    window.set_device_index(index as i32);
    let (pairs, mut rates, mut buffers) = audio_capabilities(devices, index as i32);
    for (items, value) in [
        (&mut rates, selection.sample_rate),
        (&mut buffers, selection.buffer_frames),
    ] {
        if let Some(value) = value {
            let value = value.to_string();
            if !items.contains(&value) {
                items.push(value);
            }
        }
    }
    let find = |items: &[String], target: String| {
        items.iter().position(|s| s == &target).unwrap_or(0) as i32
    };
    window.set_pair_index(if pairs.is_empty() {
        -1
    } else {
        find(&pairs, (u32::from(selection.first_channel) + 1).to_string())
    });
    window.set_rate_index(find(
        &rates,
        selection
            .sample_rate
            .map_or_else(|| "Sistema".into(), |n| n.to_string()),
    ));
    window.set_buffer_index(find(
        &buffers,
        selection
            .buffer_frames
            .map_or_else(|| "Sistema".into(), |n| n.to_string()),
    ));
    choices.set_audio_options(pairs, rates, buffers);
    window.invoke_sync_audio_labels();
}

/// Match the React scheduler: choose the future loop end closest to the
/// requested remaining time, with earlier laps winning exact ties.
fn nearest_loop_end(
    status: &olooper_core::player_status::PlayerStatus,
    desired: Duration,
) -> Option<(Duration, Duration)> {
    let speed = if status.pitch_lock {
        1.0
    } else {
        f64::from(status.speed_pct) / 100.0
    };
    let span = status.loop_end_ms.checked_sub(status.loop_start_ms)? as f64;
    if !status.loaded || !speed.is_finite() || speed <= 0.0 || span <= 0.0 {
        return None;
    }
    let period = span / speed;
    let position = status
        .position_ms
        .clamp(status.loop_start_ms, status.loop_end_ms);
    let first = (status.loop_end_ms - position) as f64 / speed;
    let extra = if status.loop_enabled {
        ((desired.as_secs_f64() * 1000.0 - first) / period - 0.5 - 1e-9)
            .ceil()
            .max(0.0)
    } else {
        0.0
    };
    Some((
        Duration::from_secs_f64((first + extra * period) / 1000.0),
        Duration::from_secs_f64(period / 1000.0),
    ))
}

fn random_timing(
    status: &olooper_core::player_status::PlayerStatus,
    nominal_remaining: Duration,
    queued: bool,
) -> (u64, bool) {
    // Once queued, the engine commits at the next boundary. Keep following
    // playback while it prepares the track instead of freezing the display.
    let desired = if queued {
        Duration::ZERO
    } else {
        nominal_remaining
    };
    let (remaining, preload_due) = nearest_loop_end(status, desired)
        .map(|(target, period)| (target, target <= Duration::from_secs(1).min(period / 2)))
        .unwrap_or((nominal_remaining, nominal_remaining.is_zero()));
    let seconds_left = remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0);
    (seconds_left, status.playing && !queued && preload_due)
}

#[derive(Clone, Default)]
struct SearchRevision {
    latest: Arc<AtomicU64>,
    value: u64,
}

impl SearchRevision {
    fn next(latest: &Arc<AtomicU64>) -> Self {
        Self {
            latest: Arc::clone(latest),
            value: latest.fetch_add(1, Ordering::Relaxed) + 1,
        }
    }

    fn is_current(&self) -> bool {
        self.latest.load(Ordering::Relaxed) == self.value
    }
}

enum Command {
    LibraryPrepared,
    AudioLoadChanged,
    Open(PathBuf),
    Create(PathBuf),
    ImportConfigured(Vec<PathBuf>, bool, bool),
    ImportDropped(PathBuf, Vec<PathBuf>),
    ImportTablist(String),
    ImportRandomTablist,
    CancelImport,
    SearchTablist(String, usize),
    ExportTrack(i64, PathBuf),
    ConvertTrack(i64),
    AnalyzeBpm(PathBuf, i64),
    ReanalyzeBpm(BpmScope),
    CancelBpm,
    SaveBpm(PathBuf, i64, f64),
    SetCue(i64, i64, f32),
    JumpCue(i64),
    ClearCue(i64),
    Load(i64),
    Search(String, SearchRevision),
    Navigate(i32),
    Playlist(Option<usize>),
    Favorites,
    ToggleFavorite(i64),
    ToggleCurrentFavorite,
    MovePlaylistTrack(i64, i32),
    Looper(String),
    DeleteTrack(i64, bool),
    DeleteLooper(String, bool),
    RemoveMissing(PathBuf, i64, bool, bool),
    RestoreMissing(PathBuf, i64, bool, PathBuf),
    DeletePlaylist(usize),
    CreatePlaylist(String),
    AddToPlaylist(usize),
    Play,
    TogglePlayback,
    Pause,
    Seek(f32),
    SeekRelative(i32),
    Volume(f32),
    AdjustVolume(f32),
    AdjustSpeed(f32),
    Stop,
    ToggleLoop,
    TogglePitchLock,
    LoopStart,
    LoopEnd,
    RandomNow,
    ConfigureRandom(Option<u64>),
    ConfigureRounds(u32),
    ToggleRounds(u32),
    SetOutput(player::OutputSelection),
    TestOutput(player::OutputSelection),
}

enum Update {
    PracticeSettings(bool, bool, Option<String>),
    PracticeCleared(Option<String>),
    PracticeView(u32, bool, Result<practice::View, String>),
    PracticeStreak(i32),
    Library(PathBuf, TrackView),
    LibraryOpening(bool),
    Tracks(TrackView),
    SearchTracks(TrackView, SearchRevision),
    TrackChanged(usize, TrackRow),
    Playlists(Vec<String>),
    Loopers(u64, Vec<LooperData>),
    LooperCover(u64, usize, image::RgbImage),
    OutputDevices(Vec<player::AudioOutputDevice>),
    OutputApplied(player::OutputSelection, &'static str),
    OutputRejected(String),
    MidiInputs(Vec<olooper_core::midi::MidiInputInfo>),
    MidiOutputs(
        Vec<olooper_core::midi::MidiOutputInfo>,
        Option<String>,
        bool,
    ),
    MidiBindings(Vec<[(String, bool); 2]>),
    MidiActivity(usize),
    MidiReceived(String),
    MidiInputActivity,
    MidiConnected(String),
    MidiLearning(Option<(usize, usize)>),
    MidiNavigation(i32),
    CueState(u64, bool, [Option<i64>; 4]),
    MidiMessage(String),
    Loaded(i64, String, u64, Option<f64>),
    Waveform(u64, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>),
    TrackCover(u64, slint::SharedPixelBuffer<slint::Rgb8Pixel>),
    Status(olooper_core::player_status::PlayerStatus),
    ResetPlayhead,
    Message(String),
    ImportFinished(String),
    ImportCancelable(bool),
    ImportActivity(String, String, usize, usize),
    ImportEntry(ImportLogRow),
    ImportCancelled,
    MissingAudio(PathBuf, Track),
    AudioRestored(PathBuf, i64, bool, Result<(), String>),
    MissingRemoved(i64, Option<String>),
    TablistResults(String, usize, usize, Vec<TablistRow>),
    TablistSources(Vec<String>),
    TablistSearchError(String),
    BpmSuggestion(PathBuf, i64, Result<Option<f64>, String>),
    BpmSaved(PathBuf, i64, f64),
    ActiveBpm(i64, Option<f64>),
    BpmBatchStarted(usize),
    BpmBatchProgress(BpmProgress, Vec<bpm_batch::MissingFile>),
    RandomStatus(bool, String),
    RoundGuide(u32),
    Error(String),
}

fn tap_tempo(taps: &mut Vec<Instant>, now: Instant) -> Option<f64> {
    if taps
        .last()
        .is_some_and(|last| now.duration_since(*last) > Duration::from_secs(3))
    {
        taps.clear();
    }
    taps.push(now);
    if taps.len() > 8 {
        taps.remove(0);
    }
    if taps.len() < 2 {
        return None;
    }
    let bpm = 60.0 * (taps.len() - 1) as f64 / now.duration_since(taps[0]).as_secs_f64();
    (bpm.is_finite() && (20.0..=300.0).contains(&bpm)).then_some(bpm)
}

fn cue_state(metadata: &olooper_core::library::SeratoMetadata) -> [Option<i64>; 4] {
    let mut slots = [Some(0), None, None, None];
    for cue in &metadata.cues {
        if (2..=4).contains(&cue.slot) {
            slots[(cue.slot - 1) as usize] = Some(cue.position_ms);
        }
    }
    slots
}

fn tablist_sources(tracks: &[Track]) -> Vec<String> {
    tracks
        .iter()
        .filter(|track| track.source_type == "tablist")
        .map(|track| track.source_path.clone())
        .collect()
}

fn mark_downloaded(rows: &mut [TablistRow], sources: &[String]) {
    let mut counts = HashMap::new();
    for source in sources {
        *counts.entry(tablist::route_key(source)).or_insert(0usize) += 1;
    }
    for row in rows {
        let total = row.loops.parse::<usize>().unwrap_or(0);
        row.downloaded = total > 0
            && counts
                .get(tablist::route_key(&row.path))
                .copied()
                .unwrap_or(0)
                >= total;
    }
}

fn can_convert_to_mp3(track: &Track) -> bool {
    track.exists && track.audio_storage == "extracted" && track.codec.eq_ignore_ascii_case("wav")
}

struct NoTablist;
impl TablistProvider for NoTablist {
    fn resolve(&self, _: &str) -> Result<TablistPage, String> {
        Err("Tablist no está disponible en Slint".into())
    }
    fn cover(&self, _: &str, _: &str) -> Result<Vec<u8>, String> {
        Err("Tablist no está disponible en Slint".into())
    }
    fn track(&self, _: &TablistTrack, _: &str) -> Result<Vec<u8>, String> {
        Err("Tablist no está disponible en Slint".into())
    }
}

fn import_entry(tx: &UpdateSender, item: &str, detail: impl Into<SharedString>, error: bool) {
    let _ = tx.send(Update::ImportEntry(ImportLogRow {
        item: item.into(),
        detail: detail.into(),
        error,
    }));
}

fn import_error(tx: &UpdateSender, item: &str, error: &str) {
    if error == "import cancelled" {
        let _ = tx.send(Update::ImportCancelled);
    } else {
        import_entry(tx, item, error, true);
    }
}

fn import_activity(tx: &UpdateSender, event: &import_jobs::ImportProgress, item: &str) {
    let stage = match event.stage.as_str() {
        "copying source" => "Preparando copia del contenedor",
        "reading source" => "Leyendo contenedor",
        "analyzing" => "Analizando contenedor",
        "extracting" => "Decodificando audio y calculando BPM",
        "adjusting BPM" => "Preparando el BPM detectado",
        "adjusting loops" => "Ajustando bucle",
        "inserting in library" => "Guardando en la biblioteca",
        "looking up Tablist looper" => "Buscando en Tablist",
        "downloading Tablist track" => "Descargando pista",
        "importing Tablist track" => "Guardando pista de Tablist",
        _ => "Procesando audio",
    };
    let _ = tx.send(Update::ImportActivity(
        stage.into(),
        item.into(),
        event.current,
        event.total,
    ));
}

fn import_tablist(
    root: &std::path::Path,
    url: &str,
    tx: &UpdateSender,
    job_id: &str,
) -> Result<String, String> {
    let job = ImportJob {
        root: root.to_path_buf(),
        kind: ImportKind::Tablist,
        extract_audio: false,
        copy_source: false,
        paths: vec![url.to_owned()],
        cover_path: None,
        job_id: job_id.to_owned(),
    };
    let terminal = std::cell::RefCell::new(None);
    import_jobs::run_job(&job, &tablist::Provider, |event| {
        if event.done {
            if let Some(error) = &event.error {
                import_error(tx, "Tablist", error);
            }
            if let Some(reports) = &event.custom_report {
                for report in reports {
                    if let Some(error) = &report.error {
                        import_error(tx, &report.file, error);
                    } else {
                        let detail = if report.added {
                            "Añadida"
                        } else {
                            "Ya existente"
                        };
                        import_entry(tx, &report.file, detail, false);
                    }
                }
            }
            let failure = event.error.as_ref().or_else(|| {
                event
                    .custom_report
                    .as_ref()?
                    .iter()
                    .find_map(|report| report.error.as_ref())
            });
            let summary = match failure {
                Some(error) => format!("Tablist: {} — {error}", event.detail),
                None => format!("Tablist: {}", event.detail),
            };
            *terminal.borrow_mut() = Some(summary);
        } else {
            import_activity(tx, &event, &event.detail);
        }
    });
    terminal
        .into_inner()
        .ok_or_else(|| "Tablist no devolvió el resultado de la importación".into())
}

#[derive(Default)]
enum Collection {
    #[default]
    All,
    Playlist(usize),
    Favorites,
    Looper(String),
}

fn looper_key(track: &Track) -> &str {
    if track.source_type == "custom" {
        CUSTOM_AUDIO_GROUP
    } else {
        &track.source_hash
    }
}

struct LooperData {
    key: String,
    title: String,
    count: i32,
    downloaded: bool,
}

fn looper_rows(tracks: &[Track]) -> Vec<LooperData> {
    let mut groups = HashMap::new();
    for track in tracks {
        let key = looper_key(track);
        let group = groups.entry(key).or_insert_with(|| LooperData {
            key: key.into(),
            title: if track.source_type == "custom" {
                "Audios importados".into()
            } else {
                track.looper_name.clone().into()
            },
            count: 0,
            downloaded: false,
        });
        group.count += 1;
        group.downloaded |= track.source_type == "tablist" || track.audio_storage == "extracted";
    }
    let mut rows: Vec<_> = groups.into_values().collect();
    rows.sort_by(|a, b| (&a.title, &a.key).cmp(&(&b.title, &b.key)));
    rows
}

#[derive(Default)]
// Both tables refer to the current track vector by position. Rebuild the
// index when tracks are added, removed, or reordered.
struct CatalogFilter {
    indices: HashMap<i64, usize>,
    terms: Vec<[String; 3]>,
    labels: Option<TrackLabels>,
}

impl CatalogFilter {
    fn index_of(&self, id: i64) -> Option<usize> {
        self.indices.get(&id).copied()
    }

    fn visible_position(
        &self,
        visible: &[usize],
        collection: &Collection,
        id: Option<i64>,
    ) -> Option<usize> {
        let index = self.index_of(id?)?;
        // Only playlists can reorder the catalog in matching_indices.
        if matches!(collection, Collection::Playlist(_)) {
            visible.iter().position(|&i| i == index)
        } else {
            visible.binary_search(&index).ok()
        }
    }

    fn track<'a>(&self, tracks: &'a [Track], id: i64) -> Option<&'a Track> {
        self.index_of(id)
            .and_then(|index| tracks.get(index))
            .filter(|track| track.id == id)
    }

    fn new(tracks: &[Track]) -> Self {
        Self {
            indices: tracks
                .iter()
                .enumerate()
                .map(|(index, track)| (track.id, index))
                .collect(),
            terms: tracks.iter().map(Self::terms).collect(),
            labels: None,
        }
    }

    fn refresh_label(&self, index: usize, track: &Track) {
        if let Some(labels) = &self.labels {
            labels.write().unwrap()[index] = TrackLabel::from(track);
        }
    }

    fn terms(track: &Track) -> [String; 3] {
        [&track.title, &track.looper_name, &track.tags].map(|text| text.to_lowercase())
    }

    /// Return whether editing this track can change the results of a search.
    fn refresh_track(&mut self, index: usize, track: &Track) -> bool {
        self.refresh_label(index, track);
        let updated = Self::terms(track);
        let changed = self.terms[index] != updated;
        self.terms[index] = updated;
        changed
    }

    fn prepare_labels(&mut self, tracks: &[Track]) -> &TrackLabels {
        self.labels.get_or_insert_with(|| {
            Arc::new(std::sync::RwLock::new(
                tracks.iter().map(TrackLabel::from).collect(),
            ))
        })
    }

    fn visible_labels(&mut self, tracks: &[Track], visible: &[usize]) -> TrackView {
        TrackView::new(Arc::clone(self.prepare_labels(tracks)), visible)
    }

    fn matching_indices(
        &self,
        tracks: &[Track],
        query: &str,
        collection: &Collection,
        playlists: &[Playlist],
    ) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        if query.is_empty() && matches!(collection, Collection::All) {
            return (0..tracks.len()).collect();
        }
        let matches = |index: usize| self.matches_query(index, &query);
        if let Collection::Playlist(index) = collection {
            // Use the playlist order rather than the library's sort order.
            let Some(playlist) = playlists.get(*index) else {
                return Vec::new();
            };
            return playlist
                .track_ids
                .iter()
                .filter_map(|&id| self.index_of(id))
                .filter(|&index| matches(index))
                .collect();
        }
        tracks
            .iter()
            .enumerate()
            .filter(|(index, track)| {
                let in_collection = match collection {
                    Collection::Favorites => track.favorite,
                    Collection::Looper(key) => looper_key(track) == key,
                    _ => true,
                };
                in_collection && matches(*index)
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn matches_query(&self, index: usize, normalized: &str) -> bool {
        normalized.is_empty()
            || self.terms[index]
                .iter()
                .any(|text| text.contains(normalized))
    }
}

fn track_row(track: &Track) -> TrackRow {
    TrackLabel::from(track).row()
}

fn update_visible_track(tx: &UpdateSender, visible: &[usize], index: usize, track: &Track) {
    // Positions in the Slint model are offsets into `visible`, not into the catalog.
    for (row, &catalog_index) in visible.iter().enumerate() {
        if catalog_index == index {
            let _ = tx.send(Update::TrackChanged(row, track_row(track)));
        }
    }
}

fn midi_output_choices(
    outputs: Vec<olooper_core::midi::MidiOutputInfo>,
    selected: Option<&str>,
) -> (Vec<String>, Vec<SharedString>, i32) {
    let mut ids = Vec::new();
    let mut labels = vec![SharedString::from("Sin salida")];
    for output in outputs {
        ids.push(output.id);
        labels.push(output.name.into());
    }
    let index = selected
        .map(|id| {
            if let Some(position) = ids.iter().position(|candidate| candidate == id) {
                position + 1
            } else {
                ids.push(id.to_string());
                labels.push(format!("{id} (no disponible)").into());
                ids.len()
            }
        })
        .unwrap_or(0);
    (ids, labels, index as i32)
}

fn choose_random<'a>(
    tracks: &'a [Track],
    visible: &[usize],
    selected_id: Option<i64>,
    played: &HashSet<i64>,
    rng: &mut impl rand::Rng,
) -> Option<(&'a Track, bool)> {
    // Uniform rejection sampling avoids scanning a large view early in a
    // cycle. Bound the retries for sparse views and nearly exhausted cycles.
    if visible.len() > 8 {
        for _ in 0..8 {
            let index = visible[rng.random_range(0..visible.len())];
            if let Some(track) = tracks.get(index).filter(|track| {
                track.exists && Some(track.id) != selected_id && !played.contains(&track.id)
            }) {
                return Some((track, false));
            }
        }
    }
    let candidates = || {
        visible
            .iter()
            .filter_map(|&index| tracks.get(index))
            .filter(|track| track.exists && Some(track.id) != selected_id)
    };
    let mut available = 0usize;
    let mut count = 0;
    for track in candidates() {
        available += 1;
        count += usize::from(!played.contains(&track.id));
    }
    if count == 0 {
        if available == 0 {
            return None;
        }
        return candidates()
            .nth(rng.random_range(0..available))
            .map(|track| (track, true));
    }
    // Sample uniformly without allocating a temporary vector. The successful
    // load, rather than a speculative/preloaded selection, records history.
    candidates()
        .filter(|track| !played.contains(&track.id))
        .nth(rng.random_range(0..count))
        .map(|track| (track, false))
}

fn random_candidate<'a>(
    tracks: &'a [Track],
    visible: &[usize],
    selected_id: Option<i64>,
    played: &mut HashSet<i64>,
    rng: &mut impl rand::Rng,
) -> Option<&'a Track> {
    let (track, reset_cycle) = choose_random(tracks, visible, selected_id, played, rng)?;
    if reset_cycle {
        played.clear();
        played.extend(selected_id);
    }
    Some(track)
}

#[derive(Default)]
struct LookAhead {
    // Outer None means the visible scope or current track changed.
    random: Option<Option<(i64, bool)>>,
}

impl LookAhead {
    fn take_random<'a>(
        &mut self,
        tracks: &'a [Track],
        filter: &CatalogFilter,
        visible: &[usize],
        selected: Option<i64>,
        played: &mut HashSet<i64>,
    ) -> Option<&'a Track> {
        if let Some((id, reset_cycle)) = self.random.take().flatten() {
            if let Some(track) = filter.track(tracks, id) {
                if reset_cycle {
                    played.clear();
                    played.extend(selected);
                }
                return Some(track);
            }
        }
        random_candidate(tracks, visible, selected, played, &mut rand::rng())
    }
}

fn waveform_pixels(peaks: &[f32]) -> slint::SharedPixelBuffer<slint::Rgba8Pixel> {
    let mut pixels = slint::SharedPixelBuffer::new(peaks.len() as u32, WAVEFORM_HEIGHT);
    if peaks.is_empty() {
        return pixels;
    }
    let half_rows = WAVEFORM_HEIGHT as usize / 2;
    let half = half_rows as f32;
    let (top, bottom) = pixels
        .make_mut_slice()
        .split_at_mut(half_rows * peaks.len());
    // Both color and coverage depend only on distance from the center.
    // Mirror each completed row rather than rasterizing it a second time.
    for (y, (row, mirror)) in top
        .chunks_exact_mut(peaks.len())
        .zip(bottom.rchunks_exact_mut(peaks.len()))
        .enumerate()
    {
        let distance = half - y as f32 - 0.5;
        let shade = distance / half;
        let r = (40.0 + 78.0 * shade) as u8;
        let g = (100.0 + 101.0 * shade) as u8;
        let b = (165.0 + 90.0 * shade) as u8;
        for (pixel, peak) in row.iter_mut().zip(peaks) {
            *pixel = slint::Rgba8Pixel {
                r,
                g,
                b,
                a: ((peak * (half - 2.0) - distance + 0.5).clamp(0.0, 1.0) * 255.0) as u8,
            };
        }
        mirror.copy_from_slice(row);
    }
    pixels
}

fn cover_reader(bytes: Vec<u8>) -> image::ImageReader<std::io::Cursor<Vec<u8>>> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    reader.limits(limits);
    reader
}

fn decode_track_cover(bytes: Vec<u8>) -> Option<slint::SharedPixelBuffer<slint::Rgb8Pixel>> {
    use image::ImageDecoder as _;

    let decoder = cover_reader(bytes).into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if decoder.color_type() == image::ColorType::Rgb8 {
        let mut pixels = slint::SharedPixelBuffer::new(width, height);
        decoder.read_image(pixels.make_mut_bytes()).ok()?;
        Some(pixels)
    } else {
        let rgb = image::DynamicImage::from_decoder(decoder).ok()?.into_rgb8();
        Some(slint::SharedPixelBuffer::clone_from_slice(
            rgb.as_raw(),
            width,
            height,
        ))
    }
}

fn refresh_loopers(
    tracks: &[Track],
    root: &std::path::Path,
    tx: &UpdateSender,
    requests: &mpsc::Sender<(u64, PathBuf, Vec<String>)>,
    generation: &AtomicU64,
) {
    publish_loopers(looper_rows(tracks), root, tx, requests, generation);
}

fn publish_loopers(
    rows: Vec<LooperData>,
    root: &std::path::Path,
    tx: &UpdateSender,
    requests: &mpsc::Sender<(u64, PathBuf, Vec<String>)>,
    generation: &AtomicU64,
) {
    let keys = rows.iter().map(|row| row.key.to_string()).collect();
    let epoch = generation.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = tx.send(Update::Loopers(epoch, rows));
    let _ = requests.send((epoch, root.to_owned(), keys));
}

fn cover_worker(
    rx: mpsc::Receiver<(u64, PathBuf, Vec<String>)>,
    tx: UpdateSender,
    generation: Arc<AtomicU64>,
) {
    while let Ok((epoch, root, keys)) = rx.recv() {
        for (index, key) in keys.into_iter().enumerate() {
            if generation.load(Ordering::SeqCst) != epoch {
                break;
            }
            if let Some(cover) = Library::read_group_cover(&root, &key)
                .ok()
                .flatten()
                .and_then(|bytes| cover_reader(bytes).decode().ok())
            {
                let cover = cover.into_rgb8();
                let thumbnail = image::imageops::thumbnail(&cover, 32, 32);
                if tx
                    .send(Update::LooperCover(epoch, index, thumbnail))
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

struct TrackLoad {
    track: Track,
    autoplay: bool,
    boundary: bool,
}

fn ensure_playback_source(
    library: &Library,
    track: &Track,
    updates: &UpdateSender,
) -> Result<(), String> {
    if std::path::Path::new(&track.file_path).is_file() {
        return Ok(());
    }
    let _ = updates.send(Update::MissingAudio(library.root.clone(), track.clone()));
    Err(format!("No se encuentra el archivo de «{}».", track.title))
}

fn load_track(
    library: &Library,
    engine: &player::EngineClient,
    track: &Track,
    autoplay: bool,
    boundary: bool,
    updates: &UpdateSender,
) -> Result<TrackLoad, String> {
    perf_mark("load-request");
    let request = match library.playback_request(track.id) {
        Ok(request) => request,
        Err(error) => {
            ensure_playback_source(library, track, updates)?;
            return Err(error);
        }
    };
    engine.load_request(request.at_loop_end(boundary))?;
    Ok(TrackLoad {
        track: track.clone(),
        autoplay,
        boundary,
    })
}

struct ArtworkRequest {
    generation: u64,
    root: PathBuf,
    cache: Option<PathBuf>,
    track: Track,
}

struct PreparedLibrary {
    library: Library,
    tracks: Vec<Track>,
    filter: CatalogFilter,
    playlists: Vec<Playlist>,
    loopers: Vec<LooperData>,
    tablist_sources: Vec<String>,
    waveform_cache: Option<PathBuf>,
}

static PERF_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

fn perf_mark(event: &str) {
    if let Some(start) = PERF_START.get() {
        eprintln!(
            "[olooper:timing] {event} us={}",
            start.elapsed().as_micros()
        );
    }
}

struct BpmBatchSnapshot {
    tracks: Vec<Track>,
    filter: CatalogFilter,
    missing: Vec<bpm_batch::MissingFile>,
}

fn startup_library(remembered: Option<PathBuf>, portable: Option<PathBuf>) -> Option<PathBuf> {
    remembered
        .into_iter()
        .chain(portable)
        .find(|path| path.join("olooper.db").is_file())
}

fn can_import(app: &AppWindow) -> bool {
    app.get_library_open() && !app.get_library_opening() && !app.get_importing()
}

fn prepare_library(path: PathBuf, create: bool) -> Result<PreparedLibrary, String> {
    perf_mark("catalog-open-start");
    if create {
        if std::fs::read_dir(&path)
            .map_err(|error| error.to_string())?
            .next()
            .is_some()
        {
            return Err("Para crear una biblioteca selecciona una carpeta vacía.".into());
        }
    } else if !path.join("olooper.db").is_file() {
        return Err(
            "La carpeta no contiene olooper.db; no se ha creado ninguna biblioteca.".into(),
        );
    }
    let portable = settings::portable_library().as_ref() == Some(&path);
    if portable && !create && !Library::is_portable_catalog(&path)? {
        return Err(
            "La biblioteca del USB no está marcada como portable; no se ha modificado.".into(),
        );
    }
    let library = if create {
        Library::open(&path)?
    } else {
        Library::open_existing(&path)?
    };
    if create && (portable || settings::single_file_mode()) {
        library.enable_portable()?;
    }
    perf_mark("catalog-opened");
    let mut tracks = library.list_tracks_metadata()?;
    perf_mark("catalog-sql-ready");
    let mut availability = olooper_core::file_availability::FileAvailability::new(|path: &str| {
        std::path::Path::new(path).is_file()
    });
    for track in &mut tracks {
        track.exists = availability.is_file(&track.file_path);
    }
    perf_mark("catalog-read");
    let mut filter = CatalogFilter::new(&tracks);
    perf_mark("catalog-index-ready");
    filter.prepare_labels(&tracks);
    let loopers = looper_rows(&tracks);
    let tablist_sources = tablist_sources(&tracks);
    perf_mark("catalog-display-ready");
    Ok(PreparedLibrary {
        tracks,
        filter,
        loopers,
        tablist_sources,
        playlists: library.list_playlists()?,
        waveform_cache: library
            .cache_directory(&[".olooper-cache", "waveforms"])
            .ok(),
        library,
    })
}

fn artwork_worker(
    rx: mpsc::Receiver<ArtworkRequest>,
    tx: UpdateSender,
    engine: player::EngineClient,
) {
    while let Ok(first) = rx.recv() {
        let request = rx.try_iter().last().unwrap_or(first);
        let wave = request.cache.and_then(|cache| {
            perf_mark("wave-peaks-start");
            let data = engine
                .waveform_peaks(&request.track.playback_path, WAVEFORM_BUCKETS, &cache)
                .ok()
                .filter(|data| !data.peaks.is_empty())?;
            perf_mark("wave-peaks-ready");
            let pixels = waveform_pixels(&data.peaks);
            perf_mark("wave-raster-ready");
            Some(pixels)
        });
        if tx.send(Update::Waveform(request.generation, wave)).is_err() {
            break;
        }
        if let Some(cover) = Library::read_group_cover(&request.root, &request.track.source_hash)
            .ok()
            .flatten()
            .and_then(decode_track_cover)
        {
            if tx
                .send(Update::TrackCover(request.generation, cover))
                .is_err()
            {
                break;
            }
        }
    }
}

fn guard_background<T>(operation: &str, run: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        .map_err(|_| format!("{operation} terminó inesperadamente; puedes intentarlo de nuevo."))
}

fn index_import_result(
    result: Result<(String, Vec<Track>), String>,
) -> Result<(String, Vec<Track>, CatalogFilter), String> {
    result.map(|(summary, tracks)| {
        let filter = CatalogFilter::new(&tracks);
        (summary, tracks, filter)
    })
}

fn reconcile_favorites(tracks: &mut [Track], filter: &CatalogFilter, changed: &HashMap<i64, bool>) {
    // A background catalog snapshot can predate a favorite toggle. Reapply
    // just that flag so other changes from the import remain intact.
    for (&id, &favorite) in changed {
        if let Some(track) = filter
            .index_of(id)
            .and_then(|index| tracks.get_mut(index))
            .filter(|track| track.id == id)
        {
            track.favorite = favorite;
        }
    }
}

fn worker(
    rx: mpsc::Receiver<Command>,
    tx: UpdateSender,
    engine: player::EngineClient,
    wake: std::sync::Weak<mpsc::Sender<Command>>,
    practice_send: Option<mpsc::Sender<practice::Command>>,
) {
    static IMPORT_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let mut practice_playing = false;
    let (cover_tx, cover_rx) = mpsc::channel();
    let cover_generation = Arc::new(AtomicU64::new(0));
    let cover_updates = tx.clone();
    let cover_epoch = Arc::clone(&cover_generation);
    std::thread::spawn(move || cover_worker(cover_rx, cover_updates, cover_epoch));
    let (artwork, artwork_rx) = mpsc::channel();
    let artwork_engine = engine.clone();
    let artwork_tx = tx.clone();
    std::thread::spawn(move || artwork_worker(artwork_rx, artwork_tx, artwork_engine));
    let (import_done, import_results) =
        mpsc::channel::<Result<(String, Vec<Track>, CatalogFilter), String>>();
    let (library_ready, library_results) = mpsc::channel::<Result<PreparedLibrary, String>>();
    let (restore_done, restore_results) = mpsc::channel::<(
        PathBuf,
        i64,
        bool,
        Result<(Vec<Track>, CatalogFilter), String>,
    )>();
    let (bpm_done, bpm_results) = mpsc::channel::<(BpmProgress, Option<BpmBatchSnapshot>)>();
    let bpm_jobs = BpmJobs::default();
    let mut active_bpm = None::<String>;
    let mut importing = false;
    let mut favorites_during_import = HashMap::new();
    let mut active_import: Option<String> = None;
    let mut opening = false;
    let mut library: Option<Library> = None;
    let mut waveform_cache = None;
    let mut tracks: Vec<Track> = Vec::new();
    let mut filter = CatalogFilter::default();
    let mut visible: Vec<usize> = Vec::new();
    let mut query = String::new();
    let mut selected_id: Option<i64> = None;
    let mut random_played = HashSet::new();
    let mut lookahead = LookAhead::default();
    let mut playlists: Vec<Playlist> = Vec::new();
    let mut collection = Collection::All;
    let mut random_interval: Option<Duration> = None;
    let mut round_bars = 0u32;
    let mut last_round_bars = None;
    let mut random_remaining = Duration::ZERO;
    let mut random_last_tick = Instant::now();
    let mut pending: Option<TrackLoad> = None;
    let mut last_status = Instant::now();
    let mut last_snapshot = None;
    let mut restores_pending = 0usize;
    let mut output_test_until = None;
    let mut last_random_status = None;
    let mut poll_timeout = IDLE_INTERVAL;
    loop {
        if let Ok(result) = library_results.try_recv() {
            opening = false;
            match result.and_then(|prepared| engine.unload().map(|_| prepared)) {
                Ok(prepared) => {
                    pending = None;
                    tracks = prepared.tracks;
                    filter = prepared.filter;
                    playlists = prepared.playlists;
                    collection = Collection::All;
                    visible = filter.matching_indices(&tracks, &query, &collection, &playlists);
                    lookahead.random = None;
                    selected_id = None;
                    round_bars = 0;
                    let _ = tx.send(Update::RoundGuide(0));
                    random_played.clear();
                    waveform_cache = prepared.waveform_cache;
                    let root = prepared.library.root.clone();
                    library = Some(prepared.library);
                    let _ = tx.send(Update::TablistSources(prepared.tablist_sources));
                    let _ = tx.send(Update::Library(
                        root,
                        filter.visible_labels(&tracks, &visible),
                    ));
                    publish_loopers(
                        prepared.loopers,
                        &library.as_ref().unwrap().root,
                        &tx,
                        &cover_tx,
                        &cover_generation,
                    );
                    let _ = tx.send(Update::Playlists(
                        playlists.iter().map(|p| p.name.clone()).collect(),
                    ));
                }
                Err(error) => {
                    let _ = tx.send(Update::Error(error));
                }
            }
            let _ = tx.send(Update::LibraryOpening(false));
        }
        if let Ok(result) = import_results.try_recv() {
            importing = false;
            active_import = None;
            let _ = tx.send(Update::ImportCancelable(false));
            let result = result.map(|(summary, mut refreshed, refreshed_filter)| {
                reconcile_favorites(&mut refreshed, &refreshed_filter, &favorites_during_import);
                tracks = refreshed;
                filter = refreshed_filter;
                let _ = tx.send(Update::TablistSources(tablist_sources(&tracks)));
                visible = filter.matching_indices(&tracks, &query, &collection, &playlists);
                lookahead.random = None;
                let _ = tx.send(Update::Tracks(filter.visible_labels(&tracks, &visible)));
                if let Some(library) = &library {
                    refresh_loopers(&tracks, &library.root, &tx, &cover_tx, &cover_generation);
                }
                summary
            });
            favorites_during_import.clear();
            let _ = tx.send(Update::ImportFinished(
                result.unwrap_or_else(|error| format!("Error: {error}")),
            ));
        }
        if let Ok((root, id, source, result)) = restore_results.try_recv() {
            restores_pending -= 1;
            importing = false;
            let result = result.map(|(mut refreshed, refreshed_filter)| {
                reconcile_favorites(&mut refreshed, &refreshed_filter, &favorites_during_import);
                tracks = refreshed;
                filter = refreshed_filter;
                visible = filter.matching_indices(&tracks, &query, &collection, &playlists);
                lookahead.random = None;
                let _ = tx.send(Update::Tracks(filter.visible_labels(&tracks, &visible)));
            });
            favorites_during_import.clear();
            let _ = tx.send(Update::AudioRestored(root, id, source, result));
        }
        for (progress, snapshot) in bpm_results.try_iter() {
            let mut missing = Vec::new();
            if progress.done() {
                importing = false;
                active_bpm = None;
                if let Some(snapshot) = snapshot {
                    if round_bars != 0 {
                        let _ = engine.set_round_guide(0, 0.0);
                        round_bars = 0;
                        let _ = tx.send(Update::RoundGuide(0));
                        let _ = tx.send(Update::Message(
                            "Guía de rondas desactivada tras el reanálisis de BPM.".into(),
                        ));
                    }
                    tracks = snapshot.tracks;
                    filter = snapshot.filter;
                    missing = snapshot.missing;
                    reconcile_favorites(&mut tracks, &filter, &favorites_during_import);
                    visible = filter.matching_indices(&tracks, &query, &collection, &playlists);
                    lookahead.random = None;
                    let _ = tx.send(Update::Tracks(filter.visible_labels(&tracks, &visible)));
                    if let Some(track) = selected_id.and_then(|id| filter.track(&tracks, id)) {
                        let _ = tx.send(Update::ActiveBpm(track.id, track.bpm));
                    }
                }
                favorites_during_import.clear();
            }
            let _ = tx.send(Update::BpmBatchProgress(progress, missing));
        }
        match rx.recv_timeout(poll_timeout) {
            Ok(command) => {
                let result = (|| -> Result<(), String> {
                    if matches!(&command, Command::Search(_, revision) if !revision.is_current()) {
                        return Ok(());
                    }
                    let create_requested = matches!(&command, Command::Create(_));
                    if pending.as_ref().is_some_and(|load| load.boundary)
                        && matches!(
                            &command,
                            Command::Pause
                                | Command::TogglePlayback
                                | Command::Stop
                                | Command::Seek(_)
                                | Command::SeekRelative(_)
                                | Command::JumpCue(_)
                                | Command::AdjustSpeed(_)
                                | Command::ToggleLoop
                                | Command::TogglePitchLock
                                | Command::LoopStart
                                | Command::LoopEnd
                                | Command::Search(..)
                                | Command::Playlist(_)
                                | Command::Favorites
                                | Command::Looper(_)
                        )
                    {
                        engine.cancel_boundary_load()?;
                        pending = None;
                    }
                    match command {
                        Command::AudioLoadChanged | Command::LibraryPrepared => {}
                        Command::Open(path) | Command::Create(path) => {
                            if importing {
                                return Err("Espera a que termine la importación".into());
                            }
                            if opening {
                                return Err("Ya se está abriendo una biblioteca".into());
                            }
                            opening = true;
                            let _ = tx.send(Update::LibraryOpening(true));
                            let _ = tx.send(Update::Message("Abriendo biblioteca…".into()));
                            let ready = library_ready.clone();
                            let wake = wake.clone();
                            std::thread::spawn(move || {
                                let result =
                                    guard_background("La apertura de la biblioteca", || {
                                        prepare_library(path, create_requested)
                                    })
                                    .and_then(|result| result);
                                perf_mark("catalog-prepared");
                                if ready.send(result).is_ok() {
                                    if let Some(sender) = wake.upgrade() {
                                        let _ = sender.send(Command::LibraryPrepared);
                                    }
                                }
                            });
                        }
                        Command::ImportConfigured(..)
                        | Command::ImportDropped(..)
                        | Command::ImportTablist(_)
                        | Command::ImportRandomTablist => {
                            if opening {
                                return Err("Espera a que se abra la biblioteca".into());
                            }
                            if importing {
                                return Err("Ya hay una importación activa".into());
                            }
                            let root = library
                                .as_ref()
                                .ok_or("Selecciona primero una biblioteca")?
                                .root
                                .clone();
                            if matches!(&command, Command::ImportDropped(expected, _) if expected != &root)
                            {
                                return Err(
                                    "La biblioteca cambió; vuelve a arrastrar los archivos.".into(),
                                );
                            }
                            importing = true;
                            favorites_during_import.clear();
                            let sequence = IMPORT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
                            let batch_id = format!("slint-{}-{sequence}", std::process::id());
                            active_import = Some(batch_id.clone());
                            let _ = tx.send(Update::ImportCancelable(true));
                            let tablist_sources = tracks
                                .iter()
                                .filter(|track| track.source_type == "tablist")
                                .map(|track| track.source_path.clone())
                                .collect::<Vec<_>>();
                            let done = import_done.clone();
                            let tx = tx.clone();
                            std::thread::spawn(move || {
                                let context_result = guard_background("La importación", || import_jobs::with_import_context(
                                    &batch_id,
                                    || {
                                        let (paths, extract_audio, copy_source) = match command {
                                            Command::ImportDropped(_, paths) => (paths, false, false),
                                            Command::ImportConfigured(paths, extract, copy) => {
                                                let (folders, mut files): (Vec<_>, Vec<_>) =
                                                    paths.into_iter().partition(|path| is_import_folder(path));
                                                if let Some(first) = folders.first() {
                                                    let folder = first.display().to_string();
                                                    let _ = tx.send(Update::ImportActivity(
                                                        "Buscando loopers en las carpetas".into(),
                                                        folder.clone(), 0, 0,
                                                    ));
                                                    match olooper_core::import_folder::scan_folders_checked(
                                                        &folders, olooper_core::cancellation::check_cancelled,
                                                    ) {
                                                        Ok(paths) => files.extend(paths.into_iter().map(PathBuf::from)),
                                                        Err(error) => {
                                                            import_error(&tx, &folder, &error);
                                                            let _ = done.send(Err(error));
                                                            return;
                                                        }
                                                    }
                                                    if files.is_empty() {
                                                        let message = "Las carpetas no contienen archivos SWF/EXE.";
                                                        import_entry(&tx, &folder, message, true);
                                                        let _ = done.send(Err(message.into()));
                                                        return;
                                                    }
                                                    let mut unique = HashSet::new();
                                                    files.retain(|file| unique.insert(file.clone()));
                                                }
                                                (files, extract, copy)
                                            }
                                            Command::ImportTablist(url) => {
                                                let result =
                                                    import_tablist(&root, &url, &tx, &batch_id)
                                                        .and_then(|summary| {
                                                            Library::read_tracks(&root)
                                                                .map(|tracks| (summary, tracks))
                                                        });
                                                let _ = done.send(index_import_result(result));
                                                return;
                                            }
                                            Command::ImportRandomTablist => {
                                                 let _ = tx.send(Update::ImportActivity(
                                                     "Buscando un looper aleatorio en Tablist".into(),
                                                     String::new(), 0, 0,
                                                 ));
                                                let result = tablist::random_looper(
                                                    &tablist_sources,
                                                )
                                                .and_then(|row| {
                                                     let _ = tx.send(Update::ImportActivity(
                                                         "Preparando descarga".into(), row.title.to_string(), 0, 0,
                                                     ));
                                                    olooper_core::cancellation::check_cancelled()?;
                                                    import_tablist(&root, &row.url, &tx, &batch_id)
                                                })
                                                .and_then(|summary| {
                                                    Library::read_tracks(&root)
                                                        .map(|tracks| (summary, tracks))
                                                });
                                                let _ = done.send(index_import_result(result));
                                                return;
                                            }
                                            _ => unreachable!(),
                                        };
                                        let mut summaries = Vec::new();
                                         for (index, path) in paths.iter().enumerate() {
                                             if olooper_core::cancellation::check_cancelled()
                                                 .is_err()
                                             {
                                                 let _ = tx.send(Update::ImportCancelled);
                                                 summaries.push("Importación cancelada; se conservan los resultados anteriores.".into());
                                                 break;
                                             }
                                             let item = format!(
                                                 "Archivo {} de {} · {}",
                                                 index + 1,
                                                 paths.len(),
                                                 path.file_name().unwrap_or(path.as_os_str()).to_string_lossy()
                                             );
                                             let Some(path_text) = path.to_str() else {
                                                 import_entry(&tx, &item, "La ruta no es válida.", true);
                                                summaries.push(format!(
                                                    "Ruta no válida: {}",
                                                    path.display()
                                                ));
                                                continue;
                                            };
                                            let kind = match path
                                                .extension()
                                                .and_then(|s| s.to_str())
                                                .unwrap_or("")
                                                .to_ascii_lowercase()
                                                .as_str()
                                            {
                                                "swf" => ImportKind::Swf,
                                                "exe" => ImportKind::Exe,
                                                ext if AUDIO_EXTENSIONS.contains(&ext) => ImportKind::Custom,
                                                 _ => {
                                                     import_entry(&tx, &item, "Formato no admitido.", true);
                                                    summaries.push(format!(
                                                        "Formato no admitido: {}",
                                                        path.display()
                                                    ));
                                                    continue;
                                                }
                                             };
                                             let _ = tx.send(Update::ImportActivity(
                                                 "Abriendo archivo".into(), item.clone(), 0, 0,
                                             ));
                                            let job = ImportJob {
                                                root: root.clone(),
                                                kind,
                                                extract_audio,
                                                copy_source,
                                                paths: vec![path_text.into()],
                                                cover_path: None,
                                                job_id: batch_id.clone(),
                                            };
                                            let terminal = std::cell::RefCell::new(None);
                                            import_jobs::run_job(&job, &NoTablist, |event| {
                                                if event.done {
                                                    *terminal.borrow_mut() = Some(event);
                                                } else {
                                                     import_activity(&tx, &event, &item);
                                                }
                                            });
                                            match terminal.into_inner() {
                                                Some(event) => {
                                                     if let Some(error) = event.error {
                                                         import_error(&tx, &item, &error);
                                                        summaries.push(format!(
                                                            "{}: {error}",
                                                            path.display()
                                                        ));
                                                    }
                                                     if let Some(report) = event.report {
                                                         import_entry(&tx, &item, format!(
                                                             "{} añadidas · {} existentes · {} fallidas",
                                                             report.added, report.already_there, report.failed.len()
                                                         ), false);
                                                         for failure in &report.failed {
                                                             import_entry(
                                                                 &tx, &format!("{item} · sonido {}", failure.id), failure.reason.as_str(), true,
                                                             );
                                                         }
                                                        summaries.push(format!(
                                                    "{}: {} añadidas, {} existentes, {} fallidas{}",
                                                    path.display(),
                                                    report.added,
                                                    report.already_there,
                                                    report.failed.len(),
                                                    report.failed.first().map_or_else(
                                                        String::new,
                                                        |e| format!(" ({})", e.reason)
                                                    )
                                                ));
                                                    }
                                                    if let Some(reports) = event.custom_report {
                                                         for report in reports {
                                                             if let Some(error) = &report.error {
                                                                 import_error(&tx, &item, error);
                                                             } else {
                                                                 import_entry(&tx, &item, if report.added { "Añadida" } else { "Ya existente" }, false);
                                                             }
                                                            summaries.push(if report.added {
                                                                format!(
                                                                    "{}: añadida",
                                                                    path.display()
                                                                )
                                                            } else {
                                                                format!(
                                                                    "{}: {}",
                                                                    path.display(),
                                                                    report.error.unwrap_or_else(
                                                                        || {
                                                                            "ya existente".into()
                                                                        }
                                                                    )
                                                                )
                                                            });
                                                        }
                                                    }
                                                }
                                                 None => {
                                                     import_entry(&tx, &item, "No se recibió el resultado final.", true);
                                                     summaries.push(format!("{}: sin resultado final", path.display()));
                                                 }
                                            }
                                        }
                                        let result = Library::read_tracks(&root)
                                            .map(|tracks| (summaries.join(" | "), tracks));
                                        let _ = done.send(index_import_result(result));
                                    },
                                )).and_then(|result| result);
                                if let Err(error) = context_result {
                                    import_error(&tx, "Importación", &error);
                                    let result = Library::read_tracks(&root)
                                        .map(|tracks| (error.clone(), tracks))
                                        .map_err(|refresh_error| {
                                            format!("{error} No se pudo actualizar el catálogo: {refresh_error}")
                                        });
                                    let _ = done.send(index_import_result(result));
                                }
                            });
                        }
                        Command::CancelImport => {
                            if let Some(id) = &active_import {
                                import_jobs::cancel(id.clone())?;
                                let _ = tx.send(Update::ImportActivity(
                                    "Cancelando importación".into(),
                                    "Se conservarán las pistas ya añadidas.".into(),
                                    0,
                                    0,
                                ));
                                let _ = tx.send(Update::ImportCancelable(false));
                            }
                        }
                        Command::SearchTablist(query, offset) => {
                            let tx = tx.clone();
                            std::thread::spawn(move || {
                                let update = match tablist::search(&query, offset) {
                                    Ok((total, rows)) => {
                                        Update::TablistResults(query, offset, total, rows)
                                    }
                                    Err(error) => Update::TablistSearchError(error),
                                };
                                let _ = tx.send(update);
                            });
                        }
                        Command::ExportTrack(id, destination) => {
                            let root = library
                                .as_ref()
                                .ok_or("Selecciona primero una biblioteca")?
                                .root
                                .clone();
                            let tx = tx.clone();
                            std::thread::spawn(move || {
                                let message = Library::open(&root)
                                    .and_then(|library| library.export_tracks(&[id], &destination))
                                    .map(|count| {
                                        format!(
                                            "{count} audio exportado a {}.",
                                            destination.display()
                                        )
                                    })
                                    .unwrap_or_else(|error| format!("Error al exportar: {error}"));
                                let _ = tx.send(Update::Message(message));
                            });
                        }
                        Command::ConvertTrack(id) => {
                            if importing || opening {
                                return Err("Espera a que termine la operación en curso.".into());
                            }
                            let root = library
                                .as_ref()
                                .ok_or("Selecciona primero una biblioteca")?
                                .root
                                .clone();
                            if !tracks
                                .iter()
                                .any(|track| track.id == id && can_convert_to_mp3(track))
                            {
                                return Err(
                                    "Solo se pueden convertir archivos WAV administrados.".into()
                                );
                            }
                            importing = true;
                            favorites_during_import.clear();
                            let done = import_done.clone();
                            std::thread::spawn(move || {
                                let result = Library::open(&root)
                                    .and_then(|library| library.convert_wav_to_mp3_320(id))
                                    .and_then(|track| {
                                        Library::read_tracks(&root).map(|tracks| {
                                            (
                                                format!(
                                                    "«{}» convertido a MP3 (320 kbps).",
                                                    track.title
                                                ),
                                                tracks,
                                            )
                                        })
                                    });
                                let _ = done.send(index_import_result(result));
                            });
                        }
                        Command::SetCue(id, slot, fraction) => {
                            if selected_id != Some(id) {
                                return Err(
                                    "La pista activa ha cambiado; no se modificó el CUE.".into()
                                );
                            }
                            let root = library
                                .as_ref()
                                .ok_or("Selecciona primero una biblioteca")?
                                .root
                                .clone();
                            let duration = filter
                                .track(&tracks, id)
                                .ok_or("Pista no encontrada")?
                                .duration_ms;
                            let position =
                                (duration as f64 * f64::from(fraction.clamp(0.0, 1000.0)) / 1000.0)
                                    .round() as i64;
                            let generation = engine.status()?.generation;
                            let tx = tx.clone();
                            std::thread::spawn(move || {
                                let message = Library::open(&root)
                                    .and_then(|library| {
                                        library.set_serato_cue(id, slot, Some(position))
                                    })
                                    .map(|metadata| {
                                        let _ = tx.send(Update::CueState(
                                            generation,
                                            true,
                                            cue_state(&metadata),
                                        ));
                                        format!(
                                            "CUE {slot} guardado en {:.2} s.",
                                            position as f64 / 1000.0
                                        )
                                    })
                                    .unwrap_or_else(|error| {
                                        format!("No se pudo guardar CUE {slot}: {error}")
                                    });
                                let _ = tx.send(Update::Message(message));
                            });
                        }
                        Command::JumpCue(slot) => {
                            let id = selected_id.ok_or("Selecciona primero una pista")?;
                            let lib = library
                                .as_ref()
                                .ok_or("Selecciona primero una biblioteca")?;
                            let track = filter
                                .indices
                                .get(&id)
                                .map(|&index| &tracks[index])
                                .ok_or("Pista no encontrada")?;
                            if !(1..=4).contains(&slot)
                                || (track.audio_storage == "embedded" && slot != 1)
                            {
                                return Err("Esta pista no admite ese CUE.".into());
                            }
                            let metadata = lib.get_serato_metadata(id)?;
                            if let Some(cue) = metadata.cues.iter().find(|cue| cue.slot == slot) {
                                let status = engine.seek(cue.position_ms.max(0) as u64)?;
                                let _ = tx.send(Update::ResetPlayhead);
                                let _ = tx.send(Update::Status(status));
                            } else if slot > 1 {
                                let position = engine.status()?.position_ms as i64;
                                let generation = engine.status()?.generation;
                                let root = lib.root.clone();
                                let tx = tx.clone();
                                std::thread::spawn(move || {
                                    match Library::open(&root).and_then(|lib| {
                                        lib.set_serato_cue(id, slot, Some(position))
                                    }) {
                                        Ok(metadata) => {
                                            let _ = tx.send(Update::CueState(
                                                generation,
                                                true,
                                                cue_state(&metadata),
                                            ));
                                            let _ = tx.send(Update::Message(format!(
                                                "CUE {slot} guardado."
                                            )));
                                        }
                                        Err(error) => {
                                            let _ = tx.send(Update::Error(error));
                                        }
                                    }
                                });
                            }
                        }
                        Command::ClearCue(slot) => {
                            if !(2..=4).contains(&slot) {
                                return Err("CUE 1 es fijo.".into());
                            }
                            let id = selected_id.ok_or("Selecciona primero una pista")?;
                            let root = library
                                .as_ref()
                                .ok_or("Selecciona primero una biblioteca")?
                                .root
                                .clone();
                            let generation = engine.status()?.generation;
                            let tx = tx.clone();
                            std::thread::spawn(move || {
                                let message = Library::open(&root)
                                    .and_then(|library| library.set_serato_cue(id, slot, None))
                                    .map(|metadata| {
                                        let _ = tx.send(Update::CueState(
                                            generation,
                                            true,
                                            cue_state(&metadata),
                                        ));
                                        format!("CUE {slot} borrado.")
                                    })
                                    .unwrap_or_else(|error| {
                                        format!("No se pudo borrar CUE {slot}: {error}")
                                    });
                                let _ = tx.send(Update::Message(message));
                            });
                        }
                        Command::Load(id) => {
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            let track = filter.track(&tracks, id).ok_or("Pista no encontrada")?;
                            ensure_playback_source(library, track, &tx)?;
                            if let Some(load) = pending
                                .as_mut()
                                .filter(|load| !load.boundary && load.track.id == id)
                            {
                                load.autoplay = true;
                                return Ok(());
                            }
                            if pending.is_none() && selected_id == Some(id) {
                                engine.play()?;
                                return Ok(());
                            }
                            engine.cancel_boundary_load()?;
                            pending = Some(load_track(library, &engine, track, true, false, &tx)?);
                            let _ = tx.send(Update::Message(format!("Cargando {}…", track.title)));
                        }
                        Command::AnalyzeBpm(root, id) => {
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            if library.root != root || opening || importing {
                                return Err("La biblioteca ha cambiado o está ocupada".into());
                            }
                            let tx = tx.clone();
                            std::thread::spawn(move || {
                                let result = guard_background("El análisis BPM", || {
                                    Library::open(&root)
                                        .and_then(|library| library.analyze_bpm(id))
                                        .map(|suggestion| suggestion.bpm)
                                })
                                .and_then(|result| result);
                                let _ = tx.send(Update::BpmSuggestion(root, id, result));
                            });
                        }
                        Command::SaveBpm(root, id, bpm) => {
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            if library.root != root || opening || importing {
                                return Err("La biblioteca ha cambiado o está ocupada".into());
                            }
                            let index = filter.index_of(id).ok_or("Pista no encontrada")?;
                            tracks[index] = library.update_bpm(id, bpm, None, true)?;
                            filter.refresh_label(index, &tracks[index]);
                            if selected_id == Some(id) && round_bars != 0 {
                                engine.set_round_guide(0, 0.0)?;
                                round_bars = 0;
                                let _ = tx.send(Update::RoundGuide(0));
                                let _ = tx.send(Update::Message(
                                    "Guía de rondas desactivada al cambiar el BPM.".into(),
                                ));
                            }
                            update_visible_track(&tx, &visible, index, &tracks[index]);
                            let _ = tx.send(Update::BpmSaved(root, id, bpm));
                        }
                        Command::ReanalyzeBpm(scope) => {
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            if opening || importing {
                                return Err("Espera a que termine la operación en curso.".into());
                            }
                            let ids = library.bpm_scope_ids(&scope)?;
                            let total = ids.len();
                            let job_id = format!(
                                "slint-bpm-{}",
                                IMPORT_SEQUENCE.fetch_add(1, Ordering::Relaxed)
                            );
                            let done = bpm_done.clone();
                            let (snapshot_tx, snapshot_rx) = mpsc::channel();
                            let job = bpm_jobs.start(
                                library.root.clone(),
                                ids,
                                job_id,
                                move |progress| {
                                    let snapshot = if progress.done() {
                                        snapshot_rx.try_recv().ok()
                                    } else {
                                        None
                                    };
                                    let _ = done.send((progress.clone(), snapshot));
                                },
                                move |root, ids, progress, publish| {
                                    let library = Library::open(root)?;
                                    let result =
                                        bpm_jobs::process_tracks(&library, ids, progress, publish);
                                    let tracks = library.list_tracks()?;
                                    let missing = bpm_batch::missing_files(&tracks, ids);
                                    let filter = CatalogFilter::new(&tracks);
                                    let _ = snapshot_tx.send(BpmBatchSnapshot {
                                        tracks,
                                        filter,
                                        missing,
                                    });
                                    result
                                },
                            )?;
                            importing = true;
                            active_bpm = Some(job);
                            let _ = tx.send(Update::BpmBatchStarted(total));
                        }
                        Command::CancelBpm => {
                            if let Some(job) = &active_bpm {
                                bpm_jobs.cancel(job)?;
                            }
                        }
                        Command::RestoreMissing(root, id, source, replacement) => {
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            if opening || importing || library.root != root {
                                let _ = tx.send(Update::AudioRestored(
                                    root,
                                    id,
                                    source,
                                    Err("La biblioteca ha cambiado o está ocupada.".into()),
                                ));
                                return Ok(());
                            }
                            let done = restore_done.clone();
                            restores_pending += 1;
                            importing = true;
                            std::thread::spawn(move || {
                                let result = guard_background("La restauración", || {
                                    bpm_batch::restore(
                                        &Library::open(&root)?,
                                        id,
                                        source,
                                        &replacement,
                                    )?;
                                    let tracks = Library::read_tracks(&root)?;
                                    let filter = CatalogFilter::new(&tracks);
                                    Ok((tracks, filter))
                                })
                                .and_then(|result| result);
                                let _ = done.send((root, id, source, result));
                            });
                        }
                        Command::Search(text, revision) => {
                            perf_mark("search-filter-start");
                            let previous = query.trim().to_lowercase();
                            let normalized = text.trim().to_lowercase();
                            let next = if !previous.is_empty() && normalized.contains(&previous) {
                                visible
                                    .iter()
                                    .copied()
                                    .filter(|&index| filter.matches_query(index, &normalized))
                                    .collect()
                            } else {
                                filter.matching_indices(&tracks, &text, &collection, &playlists)
                            };
                            perf_mark("search-filter-ready");
                            if !revision.is_current() {
                                return Ok(());
                            }
                            visible = next;
                            query = text;
                            lookahead.random = None;
                            let _ = tx.send(Update::SearchTracks(
                                filter.visible_labels(&tracks, &visible),
                                revision,
                            ));
                        }
                        Command::ToggleFavorite(_) | Command::ToggleCurrentFavorite => {
                            let id = match command {
                                Command::ToggleFavorite(id) => id,
                                _ => selected_id.ok_or("No hay una pista cargada")?,
                            };
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            let index = filter.index_of(id).ok_or("Pista no encontrada")?;
                            let track = &mut tracks[index];
                            if matches!(command, Command::ToggleCurrentFavorite)
                                && engine.status()?.path.as_deref() != Some(&track.playback_path)
                            {
                                return Err("Espera a que termine el cambio de pista".into());
                            }
                            *track = library.set_favorite(id, !track.favorite)?;
                            if importing {
                                favorites_during_import.insert(id, track.favorite);
                            }
                            let search_terms_changed = filter.refresh_track(index, track);
                            // A favorite toggle can also add or remove a row in this view.
                            if matches!(collection, Collection::Favorites) || search_terms_changed {
                                lookahead.random = None;
                                visible = filter.matching_indices(
                                    &tracks,
                                    &query,
                                    &collection,
                                    &playlists,
                                );
                                let _ = tx
                                    .send(Update::Tracks(filter.visible_labels(&tracks, &visible)));
                            } else {
                                update_visible_track(&tx, &visible, index, track);
                            }
                        }
                        Command::DeleteTrack(..)
                        | Command::DeleteLooper(..)
                        | Command::RemoveMissing(..) => {
                            if importing || opening {
                                return Err("Espera a que termine la operación en curso".into());
                            }
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            let missing_track =
                                if let Command::RemoveMissing(root, id, source, whole) = &command {
                                    if library.root != *root {
                                        return Err("La biblioteca ha cambiado.".into());
                                    }
                                    let track =
                                        library.get_track(*id)?.ok_or("Pista no encontrada")?;
                                    let path = if *source {
                                        &track.source_path
                                    } else {
                                        &track.file_path
                                    };
                                    if std::path::Path::new(path).is_file()
                                        || *whole && track.source_type == "custom"
                                        || *source
                                            && (!*whole
                                                || !matches!(
                                                    track.source_type.as_str(),
                                                    "swf" | "exe"
                                                ))
                                    {
                                        return Err(
                                        "La pista ya está disponible o no pertenece a un looper."
                                            .into(),
                                    );
                                    }
                                    Some(track)
                                } else {
                                    None
                                };
                            engine.unload()?;
                            pending = None;
                            selected_id = None;
                            lookahead.random = None;
                            if round_bars != 0 {
                                round_bars = 0;
                                let _ = tx.send(Update::RoundGuide(0));
                            }
                            let result = match command {
                                Command::DeleteTrack(id, files) => {
                                    library.remove_track_with_files(id, files).map(|_| ())
                                }
                                Command::DeleteLooper(key, files) => {
                                    let downloaded = tracks.iter().any(|track| {
                                        track.source_hash == key
                                            && (track.source_type == "tablist"
                                                || track.audio_storage == "extracted")
                                    });
                                    library
                                        .remove_looper_with_files(&key, files || downloaded)
                                        .map(|_| ())
                                }
                                Command::RemoveMissing(_, id, _, whole) => {
                                    let hash = missing_track.map(|track| track.source_hash);
                                    let result = if whole {
                                        library
                                            .remove_looper_with_files(
                                                hash.as_deref().unwrap(),
                                                false,
                                            )
                                            .map(|_| ())
                                    } else {
                                        library.remove_track_with_files(id, false).map(|_| ())
                                    };
                                    if result.is_ok() {
                                        let _ = tx.send(Update::MissingRemoved(
                                            id,
                                            hash.filter(|_| whole),
                                        ));
                                    }
                                    result
                                }
                                _ => unreachable!(),
                            };
                            tracks = library.list_tracks()?;
                            playlists = library.list_playlists()?;
                            filter = CatalogFilter::new(&tracks);
                            collection = Collection::All;
                            visible =
                                filter.matching_indices(&tracks, &query, &collection, &playlists);
                            let _ = tx.send(Update::Library(
                                library.root.clone(),
                                filter.visible_labels(&tracks, &visible),
                            ));
                            let _ = tx.send(Update::TablistSources(tablist_sources(&tracks)));
                            let _ = tx.send(Update::Playlists(
                                playlists.iter().map(|p| p.name.clone()).collect(),
                            ));
                            refresh_loopers(
                                &tracks,
                                &library.root,
                                &tx,
                                &cover_tx,
                                &cover_generation,
                            );
                            result?;
                            let _ = tx.send(Update::Message("Eliminado de la biblioteca.".into()));
                        }
                        Command::DeletePlaylist(index) => {
                            if importing || opening {
                                return Err("Espera a que termine la operación en curso".into());
                            }
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            let playlist = playlists.get(index).ok_or("Playlist no encontrada")?;
                            library.remove_playlist(playlist.id)?;
                            playlists = library.list_playlists()?;
                            collection = Collection::All;
                            visible =
                                filter.matching_indices(&tracks, &query, &collection, &playlists);
                            lookahead.random = None;
                            let _ = tx.send(Update::Playlists(
                                playlists.iter().map(|p| p.name.clone()).collect(),
                            ));
                            let _ =
                                tx.send(Update::Tracks(filter.visible_labels(&tracks, &visible)));
                            let _ = tx.send(Update::Message(
                                "Playlist eliminada; las pistas se conservan.".into(),
                            ));
                        }
                        Command::MovePlaylistTrack(id, direction) => {
                            let Collection::Playlist(index) = &collection else {
                                return Err("Selecciona una playlist".into());
                            };
                            let playlist = playlists.get(*index).ok_or("Playlist no encontrada")?;
                            let mut order = playlist.track_ids.clone();
                            let current = order
                                .iter()
                                .position(|&track| track == id)
                                .ok_or("La pista ya no está en la playlist")?;
                            let target = current as i64 + i64::from(direction);
                            if !matches!(direction, -1 | 1)
                                || target < 0
                                || target >= order.len() as i64
                            {
                                return Ok(());
                            }
                            library
                                .as_ref()
                                .ok_or("Biblioteca no seleccionada")?
                                .reorder_playlist(playlist.id, &{
                                    order.swap(current, target as usize);
                                    order
                                })?;
                            playlists = library.as_ref().unwrap().list_playlists()?;
                            visible =
                                filter.matching_indices(&tracks, &query, &collection, &playlists);
                            lookahead.random = None;
                            let _ =
                                tx.send(Update::Tracks(filter.visible_labels(&tracks, &visible)));
                        }
                        Command::Playlist(_) | Command::Favorites | Command::Looper(_) => {
                            collection = match command {
                                Command::Playlist(Some(index)) if index < playlists.len() => {
                                    Collection::Playlist(index)
                                }
                                Command::Playlist(Some(_)) => {
                                    return Err("Playlist no encontrada".into())
                                }
                                Command::Playlist(None) => Collection::All,
                                Command::Favorites => Collection::Favorites,
                                Command::Looper(key) => Collection::Looper(key),
                                _ => unreachable!(),
                            };
                            visible =
                                filter.matching_indices(&tracks, &query, &collection, &playlists);
                            lookahead.random = None;
                            let _ =
                                tx.send(Update::Tracks(filter.visible_labels(&tracks, &visible)));
                        }
                        Command::CreatePlaylist(name) => {
                            let name = name.trim();
                            if name.is_empty() {
                                return Err("Escribe un nombre para la playlist".into());
                            }
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            playlists.push(library.create_playlist(name)?);
                            let _ = tx.send(Update::Playlists(
                                playlists.iter().map(|p| p.name.clone()).collect(),
                            ));
                            let _ = tx.send(Update::Message(format!("Playlist «{name}» creada.")));
                        }
                        Command::AddToPlaylist(index) => {
                            let id = selected_id.ok_or("Selecciona primero una pista")?;
                            let playlist = playlists.get(index).ok_or("Playlist no encontrada")?;
                            let name = playlist.name.clone();
                            let library = library.as_ref().ok_or("Biblioteca no seleccionada")?;
                            let added = library.add_track_to_playlist(playlist.id, id)?;
                            if added {
                                playlists[index].track_ids.push(id);
                                if matches!(collection, Collection::Playlist(active) if active == index)
                                {
                                    visible = filter.matching_indices(
                                        &tracks,
                                        &query,
                                        &collection,
                                        &playlists,
                                    );
                                    lookahead.random = None;
                                    let _ = tx.send(Update::Tracks(
                                        filter.visible_labels(&tracks, &visible),
                                    ));
                                }
                            }
                            let _ = tx.send(Update::Message(if added {
                                format!("Pista añadida a «{name}».")
                            } else {
                                format!("La pista ya está en «{name}».")
                            }));
                        }
                        Command::Navigate(direction) => {
                            if visible.is_empty() {
                                return Err("No hay pistas visibles".into());
                            }
                            let current = filter.visible_position(
                                &visible,
                                &collection,
                                pending.as_ref().map(|load| load.track.id).or(selected_id),
                            );
                            let next = adjacent_track_index(current, visible.len(), direction);
                            let track = &tracks[visible[next]];
                            pending = Some(load_track(
                                library.as_ref().ok_or("Biblioteca no seleccionada")?,
                                &engine,
                                track,
                                true,
                                false,
                                &tx,
                            )?);
                        }
                        Command::Play | Command::TogglePlayback => {
                            let toggle = matches!(command, Command::TogglePlayback);
                            let status = engine.status()?;
                            if let Some(load) = pending.as_mut().filter(|load| !load.boundary) {
                                if !toggle || !load.autoplay {
                                    if let Some(library) = &library {
                                        ensure_playback_source(library, &load.track, &tx)?;
                                    }
                                }
                                load.autoplay = !toggle || !load.autoplay;
                            } else if toggle && status.playing {
                                engine.pause()?;
                            } else if status.loaded || !toggle {
                                if let Some((library, track)) = library
                                    .as_ref()
                                    .zip(selected_id.and_then(|id| filter.track(&tracks, id)))
                                {
                                    ensure_playback_source(library, track, &tx)?;
                                }
                                engine.play()?;
                            }
                        }
                        Command::SetOutput(selection) => {
                            if let Err(error) = engine.set_output(selection.clone()) {
                                let _ = tx.send(Update::OutputRejected(error));
                                return Ok(());
                            }
                            let _ = tx.send(Update::OutputApplied(
                                selection.clone(),
                                "Salida de audio actualizada.",
                            ));
                            if let Some(path) = settings::directory().map(|p| p.join("audio.json"))
                            {
                                if let Err(error) =
                                    settings::write(&path, &output_preferences(&selection))
                                {
                                    let _ = tx.send(Update::Error(format!(
                                        "Salida aplicada, pero no se pudo guardar: {error}"
                                    )));
                                }
                            }
                            let _ = tx.send(Update::Message("Salida de audio actualizada.".into()));
                        }
                        Command::TestOutput(selection) => {
                            engine.test_output(selection.clone())?;
                            output_test_until = Some(Instant::now() + Duration::from_secs(2));
                            let _ = tx.send(Update::OutputApplied(
                                selection,
                                "Prueba de salida L/R iniciada.",
                            ));
                        }
                        Command::Pause => {
                            if let Some(load) = pending.as_mut() {
                                load.autoplay = false;
                            }
                            if engine.status()?.loaded {
                                engine.pause()?;
                            }
                        }
                        Command::Stop => {
                            if let Some(load) = pending.as_mut() {
                                load.autoplay = false;
                            }
                            if engine.status()?.loaded {
                                let status = engine.stop()?;
                                let _ = tx.send(Update::ResetPlayhead);
                                let _ = tx.send(Update::Status(status));
                            }
                        }
                        Command::Volume(value) => {
                            engine.set_volume(value)?;
                        }
                        Command::AdjustVolume(delta) => {
                            engine.set_volume(
                                (engine.status()?.volume_pct + delta).clamp(0.0, 100.0),
                            )?;
                        }
                        Command::AdjustSpeed(delta) => {
                            let speed = engine.status()?.speed_pct;
                            engine.set_speed((speed + delta).clamp(50.0, 150.0))?;
                        }
                        Command::ToggleLoop => {
                            let status = engine.status()?;
                            let status = engine.set_loop_enabled(!status.loop_enabled)?;
                            if !status.loop_enabled && round_bars != 0 {
                                engine.set_round_guide(0, 0.0)?;
                                round_bars = 0;
                                let _ = tx.send(Update::RoundGuide(0));
                                let _ = tx.send(Update::Message(
                                    "Guía de rondas desactivada porque el bucle está apagado."
                                        .into(),
                                ));
                            }
                            library
                                .as_ref()
                                .ok_or("Biblioteca no seleccionada")?
                                .persist_practice(&status)?;
                        }
                        Command::TogglePitchLock => {
                            let status = engine.status()?;
                            engine.set_pitch_lock(!status.pitch_lock)?;
                        }
                        Command::ConfigureRounds(bars) | Command::ToggleRounds(bars) => {
                            let bars = if matches!(command, Command::ToggleRounds(_)) {
                                if round_bars > 0 {
                                    0
                                } else {
                                    last_round_bars.unwrap_or(bars)
                                }
                            } else {
                                bars
                            };
                            let bpm = if bars == 0 {
                                0.0
                            } else {
                                let id = selected_id.ok_or("Selecciona primero una pista")?;
                                let track =
                                    filter.track(&tracks, id).ok_or("Pista no encontrada")?;
                                let status = engine.status()?;
                                if status.path.as_deref() != Some(track.playback_path.as_str()) {
                                    return Err("Espera a que se cargue la pista".into());
                                }
                                if !status.loop_enabled {
                                    return Err(
                                        "Activa el bucle antes de usar la guía de rondas".into()
                                    );
                                }
                                track
                                    .bpm
                                    .ok_or("La pista necesita un BPM para la guía de rondas")?
                                    as f32
                            };
                            engine.set_round_guide(bars, bpm)?;
                            round_bars = bars;
                            if bars > 0 {
                                last_round_bars = Some(bars);
                            }
                            let _ = tx.send(Update::Message(if bars == 0 {
                                "Guía de rondas desactivada.".into()
                            } else {
                                format!("Guía de {bars} compases: comenzará al repetirse el bucle.")
                            }));
                            let _ = tx.send(Update::RoundGuide(bars));
                        }
                        Command::LoopStart => {
                            let s = engine.status()?;
                            let status = engine.set_loop_snapped(s.position_ms, s.loop_end_ms)?;
                            library
                                .as_ref()
                                .ok_or("Biblioteca no seleccionada")?
                                .persist_practice(&status)?;
                        }
                        Command::LoopEnd => {
                            let s = engine.status()?;
                            let status = engine.set_loop_snapped(s.loop_start_ms, s.position_ms)?;
                            library
                                .as_ref()
                                .ok_or("Biblioteca no seleccionada")?
                                .persist_practice(&status)?;
                        }
                        Command::RandomNow => {
                            let track = pending
                                .as_ref()
                                .filter(|load| load.boundary)
                                .and_then(|load| filter.track(&tracks, load.track.id))
                                .or_else(|| {
                                    lookahead.take_random(
                                        &tracks,
                                        &filter,
                                        &visible,
                                        selected_id,
                                        &mut random_played,
                                    )
                                })
                                .ok_or(
                                    "Random necesita otra pista disponible en la vista actual",
                                )?;
                            let was_playing = engine.status()?.playing;
                            pending = Some(load_track(
                                library.as_ref().ok_or("Biblioteca no seleccionada")?,
                                &engine,
                                track,
                                was_playing,
                                false,
                                &tx,
                            )?);
                            if let Some(interval) = random_interval {
                                random_remaining = interval;
                            }
                        }
                        Command::ConfigureRandom(minutes) => {
                            if let Some(value) = minutes {
                                if !(1..=1440).contains(&value) {
                                    return Err(
                                        "El intervalo debe estar entre 1 y 1440 minutos".into()
                                    );
                                }
                                if visible
                                    .iter()
                                    .filter(|&&i| tracks[i].exists)
                                    .nth(1)
                                    .is_none()
                                {
                                    return Err(
                                        "Random necesita al menos dos pistas disponibles".into()
                                    );
                                }
                                random_interval = Some(Duration::from_secs(value * 60));
                                random_remaining = random_interval.unwrap();
                            } else {
                                random_interval = None;
                                engine.cancel_boundary_load()?;
                                if pending.as_ref().is_some_and(|load| load.boundary) {
                                    pending = None;
                                }
                            }
                            random_last_tick = Instant::now();
                        }
                        Command::Seek(position) => {
                            let status = engine.status()?;
                            let status = engine.seek(
                                (status.duration_ms as f64
                                    * (position.clamp(0.0, 1000.0) as f64 / 1000.0))
                                    as u64,
                            )?;
                            let _ = tx.send(Update::ResetPlayhead);
                            let _ = tx.send(Update::Status(status));
                        }
                        Command::SeekRelative(delta) => {
                            let status = engine.status()?;
                            let status = engine.seek(
                                status
                                    .position_ms
                                    .saturating_add_signed(i64::from(delta))
                                    .min(status.duration_ms),
                            )?;
                            let _ = tx.send(Update::ResetPlayhead);
                            let _ = tx.send(Update::Status(status));
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    if !importing {
                        let _ = tx.send(Update::ImportFinished(String::new()));
                    }
                    let _ = tx.send(Update::Error(error));
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(job) = &active_bpm {
                    let _ = bpm_jobs.cancel(job);
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Ok(mut status) = engine.status() {
            let now = Instant::now();
            poll_timeout = poll_interval(
                status.playing
                    || status.loading
                    || status.pitch_preparing
                    || pending.is_some()
                    || output_test_until.is_some_and(|until| now < until),
                opening || importing || active_bpm.is_some() || restores_pending != 0,
            );
            let mut elapsed = now.saturating_duration_since(random_last_tick);
            random_last_tick = now;
            if let Some(load) = &pending {
                if status.loaded
                    && !status.loading
                    && status.load_error.is_none()
                    && status.path.as_deref() == Some(load.track.playback_path.as_str())
                {
                    let load = pending.take().unwrap();
                    if round_bars != 0 {
                        round_bars = 0;
                        let _ = tx.send(Update::RoundGuide(0));
                        let _ = tx.send(Update::Message(
                            "Guía de rondas desactivada al cambiar de pista.".into(),
                        ));
                    }
                    if let Some(library) = &library {
                        if ensure_playback_source(library, &load.track, &tx).is_err() {
                            let _ = engine.unload();
                            selected_id = None;
                            lookahead.random = None;
                            continue;
                        }
                    }
                    if let Some(interval) = random_interval {
                        random_remaining = interval;
                        elapsed = Duration::ZERO;
                    }
                    if load.autoplay && !status.playing {
                        match engine.play() {
                            Ok(playing) => {
                                status = playing;
                                perf_mark("play-accepted");
                            }
                            Err(error) => {
                                let _ = tx.send(Update::Error(error));
                            }
                        }
                    }
                    selected_id = Some(load.track.id);
                    lookahead.random = None;
                    random_played.insert(load.track.id);
                    let _ = tx.send(Update::Loaded(
                        load.track.id,
                        load.track.title.clone(),
                        status.generation,
                        load.track.bpm,
                    ));
                    if let Some(library) = &library {
                        let generation = status.generation;
                        if load.track.audio_storage == "embedded" {
                            let _ = tx.send(Update::CueState(
                                generation,
                                false,
                                [Some(0), None, None, None],
                            ));
                        } else {
                            let root = library.root.clone();
                            let track_id = load.track.id;
                            let editable = load.track.audio_storage == "extracted";
                            let updates = tx.clone();
                            std::thread::spawn(move || {
                                match Library::open(&root)
                                    .and_then(|lib| lib.get_serato_metadata(track_id))
                                {
                                    Ok(metadata) => {
                                        let _ = updates.send(Update::CueState(
                                            generation,
                                            editable,
                                            cue_state(&metadata),
                                        ));
                                    }
                                    Err(error) => {
                                        let _ = updates.send(Update::Error(format!(
                                            "No se pudieron leer los CUE: {error}"
                                        )));
                                    }
                                }
                            });
                        }
                        let _ = artwork.send(ArtworkRequest {
                            generation: status.generation,
                            root: library.root.clone(),
                            cache: waveform_cache.clone(),
                            track: load.track,
                        });
                    }
                } else if !status.loading
                    && (status.load_error.is_some()
                        || load.boundary && !status.playing && !status.boundary_pending)
                {
                    if let Some(library) = &library {
                        if ensure_playback_source(library, &load.track, &tx).is_err()
                            && load.boundary
                        {
                            random_interval = None;
                        }
                    }
                    pending = None;
                }
            }
            if status.playing && pending.is_none() {
                random_remaining = random_remaining.saturating_sub(elapsed);
            }
            if let Some(interval) = random_interval {
                if pending.is_none() && random_timing(&status, random_remaining, false).1 {
                    if let Some(track) = lookahead.take_random(
                        &tracks,
                        &filter,
                        &visible,
                        selected_id,
                        &mut random_played,
                    ) {
                        if let Some(lib) = &library {
                            match load_track(lib, &engine, track, false, true, &tx) {
                                Ok(load) => pending = Some(load),
                                Err(error) => {
                                    if !std::path::Path::new(&track.file_path).is_file() {
                                        random_interval = None;
                                    }
                                    let _ = tx.send(Update::Error(format!("Random: {error}")));
                                }
                            }
                        }
                    } else {
                        random_interval = None;
                        let _ = tx.send(Update::Error(
                            "Random necesita otra pista disponible".into(),
                        ));
                    }
                    if pending.is_none() {
                        random_remaining = interval;
                    }
                }
            }
            if lookahead.random.is_none()
                && pending.is_none()
                && status.loaded
                && !opening
                && !importing
            {
                if let Some(lib) = &library {
                    let random = choose_random(
                        &tracks,
                        &visible,
                        selected_id,
                        &random_played,
                        &mut rand::rng(),
                    );
                    lookahead.random = Some(random.map(|(track, reset)| (track.id, reset)));
                    let current = filter.visible_position(&visible, &collection, selected_id);
                    let next = (!visible.is_empty())
                        .then(|| &tracks[visible[adjacent_track_index(current, visible.len(), 1)]]);
                    let alternate = random
                        .map(|(track, _)| track)
                        .filter(|track| Some(track.id) != next.map(|next| next.id));
                    for track in next.into_iter().chain(alternate) {
                        if track.exists && Some(track.id) != selected_id {
                            if let Ok(request) = lib.playback_request(track.id) {
                                let _ = engine.prefetch(request);
                            }
                        }
                    }
                }
            }
            let random_status = random_interval.map(|_| {
                random_timing(
                    &status,
                    random_remaining,
                    pending.as_ref().is_some_and(|load| load.boundary),
                )
                .0
            });
            if last_random_status != random_status {
                last_random_status = random_status;
                let _ = tx.send(Update::RandomStatus(
                    random_status.is_some(),
                    random_status
                        .map(|s| format!("{}:{:02}", s / 60, s % 60))
                        .unwrap_or_default(),
                ));
            }
            let recording =
                status.playing && status.loaded && !status.loading && status.output_error.is_none();
            if recording != practice_playing {
                practice_playing = recording;
                if let Some(send) = &practice_send {
                    let _ = send.send(practice::Command::Playing(recording));
                }
            }
            if last_snapshot.as_ref() != Some(&status)
                && (!status.playing || now.duration_since(last_status) >= FRAME_INTERVAL)
            {
                last_status = now;
                last_snapshot = Some(status.clone());
                if tx.send(Update::Status(status)).is_err() {
                    break;
                }
            }
        }
    }
}

fn time(ms: u64) -> String {
    format!("{}:{:02}", ms / 60_000, (ms / 1000) % 60)
}

fn remaining_track_time(position_ms: u64, duration_ms: u64) -> String {
    time((duration_ms / 1000).saturating_sub(position_ms / 1000) * 1000)
}

const AUDIO_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "aif", "aiff", "aifc", "m4a", "mp4", "aac", "flac", "ogg", "oga",
];

fn is_import_folder(path: &std::path::Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
}

fn is_dropped_looper(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("swf") || extension.eq_ignore_ascii_case("exe")
        })
}

fn ask_import_options() -> Option<(bool, bool)> {
    fn ask(title: &str, description: &str) -> Option<bool> {
        match rfd::MessageDialog::new()
            .set_title(title)
            .set_description(description)
            .set_buttons(rfd::MessageButtons::YesNoCancel)
            .show()
        {
            rfd::MessageDialogResult::Yes => Some(true),
            rfd::MessageDialogResult::No => Some(false),
            _ => None,
        }
    }

    let extract = ask(
        "Importar loopers: audio",
        "¿Extraer los audios a la biblioteca?\n\nSi eliges No, se reproducirán desde el SWF o EXE original y ocuparán menos espacio. Los archivos de audio personalizados se copian a la biblioteca.",
    )?;
    let copy = ask(
        "Importar loopers: fuente",
        "¿Copiar también los archivos SWF o EXE a la biblioteca?\n\nSi eliges No, conserva los originales en su ubicación para poder reproducir los loopers sin extracción.",
    )?;
    if (settings::portable_library().is_some() || settings::single_file_mode()) && !extract && !copy
    {
        let proceed = rfd::MessageDialog::new()
            .set_title("Archivos externos en modo portable")
            .set_description(
                "Sin extraer el audio ni copiar los archivos SWF/EXE, los loopers dependerán de los originales y podrían dejar de funcionar al mover el USB.\n\n¿Importar de todos modos?",
            )
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if proceed != rfd::MessageDialogResult::Yes {
            return None;
        }
    }
    Some((extract, copy))
}

fn show_missing_file(app: &AppWindow, window: &MissingAudioWindow, file: &bpm_batch::MissingFile) {
    window.set_track_title(file.title().into());
    window.set_expected_path(file.path().into());
    window.set_has_looper(file.track.source_type != "custom");
    window.set_source_only(file.source);
    window.set_restoring(false);
    window.set_status(
        if file.source {
            "No se encuentra el SWF/EXE original. Localízalo o quita el looper del catálogo."
        } else {
            "Localiza el archivo original o quita la entrada del catálogo."
        }
        .into(),
    );
    show_settings(app, window);
}

fn update_missing_rows(window: &BpmBatchWindow, entries: &[bpm_batch::MissingFile]) {
    window.set_missing(ModelRc::new(VecModel::from(
        entries
            .iter()
            .map(|file| {
                let kind = if file.source {
                    "Origen SWF/EXE"
                } else {
                    "Audio"
                };
                SharedString::from(format!("{kind} · {} · {}", file.title(), file.path()))
            })
            .collect::<Vec<_>>(),
    )));
}

fn open_preferences(app: &AppWindow, window: &PreferencesWindow, tab: i32) {
    let opening = !window.window().is_visible();
    if opening {
        window.set_idle_seconds(app.get_cover_idle_seconds().to_string().into());
        let height = app.get_waveform_height();
        window.set_waveform_hidden(height == 0);
        window.set_waveform_size(match height {
            1..=86 => 0,
            154.. => 2,
            _ => 1,
        });
        window.set_show_playlists(app.get_show_playlists());
        window.set_show_library_bpm(app.get_show_library_bpm());
        window.set_low_memory_renderer(app.get_low_memory_renderer());
        window.set_message("".into());
    }
    if opening || window.get_tab() != tab {
        window.set_tab(tab);
        window.invoke_tab_changed(tab);
    }
    show_settings(app, window);
}

fn show_settings(app: &AppWindow, settings: &impl ComponentHandle) {
    use slint::winit_030::WinitWindowAccessor;

    match settings.show() {
        Ok(()) => {
            settings.window().request_redraw();
            settings
                .window()
                .with_winit_window(|window| window.focus_window());
        }
        Err(error) => app.set_message(format!("No se pudo abrir la ventana: {error}").into()),
    }
}

fn adjacent_track_index(current: Option<usize>, len: usize, direction: i32) -> usize {
    debug_assert!(len > 0);
    match (current.filter(|&index| index < len), direction < 0) {
        (Some(0) | None, true) => len - 1,
        (Some(index), true) => index - 1,
        (Some(index), false) => (index + 1) % len,
        (None, false) => 0,
    }
}

fn main() -> Result<(), slint::PlatformError> {
    use slint::winit_030::{
        winit::event::WindowEvent, WinitWindowAccessor, WinitWindowEventResult,
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    if std::env::var_os("OLOOPER_TIMING").is_some() {
        PERF_START.get_or_init(Instant::now);
    }
    let preferences_path = settings::directory().map(|directory| directory.join("display.json"));
    let preferences = preferences_path
        .as_ref()
        .ok_or_else(|| "No se encuentra el directorio de preferencias".to_string())
        .and_then(|path| settings::read(path))
        .and_then(|value| {
            value.map_or_else(
                || Ok(settings::DisplayPreferences::default()),
                |value| settings::DisplayPreferences::parse(&value),
            )
        });
    #[cfg(target_os = "macos")]
    if std::env::var_os("SLINT_BACKEND").is_none_or(|value| value.is_empty())
        && preferences
            .as_ref()
            .is_ok_and(|prefs| prefs.low_memory_renderer)
    {
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name("software".into())
            .select()?;
    }

    let app = AppWindow::new()?;
    let initialized = Rc::new(RefCell::new(None));
    let state = initialized.clone();
    let scheduled = Cell::new(false);
    let weak = app.as_weak();
    app.window().on_winit_window_event(move |_, event| {
        if matches!(event, WindowEvent::RedrawRequested) && !scheduled.replace(true) {
            let weak = weak.clone();
            let state = state.clone();
            let preferences_path = preferences_path.clone();
            let preferences = preferences.clone();
            // Return to Winit so it can draw the first frame before UI setup.
            Timer::single_shot(Duration::ZERO, move || {
                perf_mark("first-redraw");
                if let Some(app) = weak.upgrade().filter(|app| app.window().is_visible()) {
                    let result = initialize_app(app, preferences_path, preferences);
                    let failed = result.is_err();
                    perf_mark("ui-ready");
                    state.replace(Some(result));
                    if failed {
                        let _ = slint::quit_event_loop();
                    }
                }
            });
        }
        WinitWindowEventResult::Propagate
    });
    startup::start(&app);
    app.show()?;
    slint::run_event_loop()?;
    let session = initialized.borrow_mut().take().transpose()?;
    drop(session);
    Ok(())
}

// Hold the dialogs and update timer for the lifetime of the event loop.
struct AppSession {
    _practice: Option<practice::Worker>,
    _practice_stats: PracticeStatsWindow,
    _audio_wake: Arc<mpsc::Sender<Command>>,
    _timer: std::rc::Rc<Timer>,
    _preferences: PreferencesWindow,
    _bpm: BpmWindow,
    _import: ImportWindow,
    _missing: MissingAudioWindow,
    _batch: BpmBatchWindow,
}

fn initialize_app(
    app: AppWindow,
    preferences_path: Option<PathBuf>,
    preferences: Result<settings::DisplayPreferences, String>,
) -> Result<AppSession, slint::PlatformError> {
    use slint::winit_030::{
        winit::{
            event::{ElementState, MouseButton, WindowEvent},
            window::Theme,
        },
        WinitWindowAccessor, WinitWindowEventResult,
    };
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };
    app.set_mixed_import_available(cfg!(target_os = "macos"));
    let weak = app.as_weak();
    app.global::<MainFocus>().on_restore(move || {
        if let Some(app) = weak.upgrade() {
            app.invoke_focus_shortcuts();
        }
    });
    let preferences_window = PreferencesWindow::new()?;
    let practice_window = PracticeStatsWindow::new()?;
    preferences_window.set_renderer_option_available(cfg!(target_os = "macos"));
    let audio_window = &preferences_window;
    let midi_window = &preferences_window;
    let bpm_window = BpmWindow::new()?;
    let import_window = ImportWindow::new()?;
    let missing_window = MissingAudioWindow::new()?;
    let batch_window = BpmBatchWindow::new()?;
    let batch_missing = Rc::new(RefCell::new(Vec::<bpm_batch::MissingFile>::new()));
    let missing_target = Rc::new(RefCell::new(None::<(PathBuf, bpm_batch::MissingFile)>));
    let (commands, rx) = mpsc::channel();
    let import_log = Rc::new(VecModel::default());
    import_window.set_entries(ModelRc::from(import_log.clone()));
    import_window.set_status("Sin importaciones en esta sesión".into());
    for window in [
        preferences_window.window(),
        practice_window.window(),
        bpm_window.window(),
        batch_window.window(),
        import_window.window(),
        missing_window.window(),
    ] {
        window.on_winit_window_event(|window, event| {
            if matches!(event, WindowEvent::Focused(true)) {
                window.with_winit_window(|native| native.set_theme(Some(Theme::Dark)));
            }
            WinitWindowEventResult::Propagate
        });
    }
    let weak = app.as_weak();
    let import_weak = import_window.as_weak();
    app.on_show_import(move || {
        if let (Some(app), Some(window)) = (weak.upgrade(), import_weak.upgrade()) {
            show_settings(&app, &window);
        }
    });
    let import_weak = import_window.as_weak();
    import_window.on_dismiss(move || {
        if let Some(window) = import_weak.upgrade() {
            let _ = window.hide();
        }
    });
    import_window.on_show_detail(|item, detail| {
        rfd::MessageDialog::new()
            .set_title(item.as_str())
            .set_description(detail.as_str())
            .show();
    });
    let weak = app.as_weak();
    import_window.on_cancel(move || {
        if let Some(app) = weak.upgrade() {
            app.invoke_cancel_import();
        }
    });
    let target = missing_target.clone();
    let weak = missing_window.as_weak();
    missing_window.on_dismiss(move || {
        target.borrow_mut().take();
        if let Some(window) = weak.upgrade() {
            let _ = window.hide();
        }
    });
    let target = missing_target.clone();
    missing_window.window().on_close_requested(move || {
        target.borrow_mut().take();
        slint::CloseRequestResponse::HideWindow
    });
    let target = missing_target.clone();
    let weak = missing_window.as_weak();
    let send = commands.clone();
    missing_window.on_find_file(move || {
        let Some((root, file)) = target.borrow().clone() else {
            return;
        };
        let Some(window) = weak.upgrade() else { return };
        let mut picker = rfd::FileDialog::new()
            .set_title("Localizar el archivo original")
            .set_directory(&root);
        if let Some(extension) = std::path::Path::new(file.path())
            .extension()
            .and_then(|value| value.to_str())
        {
            picker = picker.add_filter("Formato original", &[extension]);
        }
        if let Some(path) = picker.pick_file() {
            if !file.source
                && rfd::MessageDialog::new()
                    .set_title("Confirmar archivo de reemplazo")
                    .set_description("Comprueba que el archivo seleccionado corresponde a esta pista. Su duración y formato no demuestran que sea el audio original; si eliges otro, se asociará a sus BPM, CUE y listas existentes. ¿Quieres continuar?")
                    .set_buttons(rfd::MessageButtons::YesNo)
                    .show()
                    != rfd::MessageDialogResult::Yes
            {
                return;
            }
            if send
                .send(Command::RestoreMissing(
                    root,
                    file.track.id,
                    file.source,
                    path,
                ))
                .is_ok()
            {
                window.set_restoring(true);
                window.set_status("Verificando el archivo seleccionado…".into());
            }
        }
    });
    let target = missing_target.clone();
    let send = commands.clone();
    missing_window.on_remove_entry(move |whole| {
        let Some((root, file)) = target.borrow().clone() else {
            return;
        };
        let description = if whole {
            "¿Quitar todas las pistas de este looper del catálogo? No se borrará ningún archivo."
        } else {
            "¿Quitar esta pista del catálogo? No se borrará ningún archivo."
        };
        if rfd::MessageDialog::new()
            .set_title("Quitar de la biblioteca")
            .set_description(description)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show()
            == rfd::MessageDialogResult::Yes
        {
            let _ = send.send(Command::RemoveMissing(
                root,
                file.track.id,
                file.source,
                whole,
            ));
        }
    });
    let send = commands.clone();
    app.on_reanalyze_library(move || {
        let _ = send.send(Command::ReanalyzeBpm(BpmScope::Library));
    });
    let send = commands.clone();
    app.on_reanalyze_looper(move |key| {
        let scope = if key == CUSTOM_AUDIO_GROUP {
            BpmScope::CustomAudio
        } else {
            BpmScope::Looper {
                source_hash: key.to_string(),
            }
        };
        let _ = send.send(Command::ReanalyzeBpm(scope));
    });
    let send = commands.clone();
    batch_window.on_cancel(move || {
        let _ = send.send(Command::CancelBpm);
    });
    let weak = batch_window.as_weak();
    batch_window.on_dismiss(move || {
        if let Some(window) = weak.upgrade() {
            let _ = window.hide();
        }
    });
    let weak = batch_window.as_weak();
    let main = app.as_weak();
    app.on_show_bpm_report(move || {
        if let (Some(app), Some(window)) = (main.upgrade(), weak.upgrade()) {
            show_settings(&app, &window);
        }
    });
    let weak = missing_window.as_weak();
    let main = app.as_weak();
    let entries = batch_missing.clone();
    let target = missing_target.clone();
    batch_window.on_inspect(move |index| {
        if let (Some(app), Some(window), Some(file)) = (
            main.upgrade(),
            weak.upgrade(),
            entries.borrow().get(index as usize).cloned(),
        ) {
            if window.get_restoring() && target.borrow().is_some() {
                return;
            }
            let root = PathBuf::from(app.get_library_label().as_str());
            show_missing_file(&app, &window, &file);
            *target.borrow_mut() = Some((root, file));
        }
    });
    midi_window.set_bindings(ModelRc::new(VecModel::from(
        midi::ACTION_LABELS
            .iter()
            .map(|name| MidiRow {
                name: (*name).into(),
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    let weak = audio_window.as_weak();
    let main = app.as_weak();
    app.on_show_audio(move || {
        if let (Some(window), Some(app)) = (weak.upgrade(), main.upgrade()) {
            open_preferences(&app, &window, 1);
        }
    });
    let weak = midi_window.as_weak();
    let main = app.as_weak();
    app.on_show_midi(move || {
        if let (Some(window), Some(app)) = (weak.upgrade(), main.upgrade()) {
            open_preferences(&app, &window, 2);
        }
    });
    let weak = preferences_window.as_weak();
    let main = app.as_weak();
    app.on_show_shortcuts(move || {
        if let (Some(window), Some(app)) = (weak.upgrade(), main.upgrade()) {
            open_preferences(&app, &window, 3);
        }
    });
    let main = app.as_weak();
    audio_window.on_audio_refresh(move || {
        if let Some(app) = main.upgrade() {
            app.invoke_refresh_outputs();
        }
    });
    let main = app.as_weak();
    audio_window.on_audio_apply(move |index, channel, rate, buffer| {
        if let Some(app) = main.upgrade() {
            app.invoke_apply_output(index, channel, rate, buffer);
        }
    });
    let main = app.as_weak();
    audio_window.on_audio_test(move |index, channel, rate, buffer| {
        if let Some(app) = main.upgrade() {
            app.invoke_test_output(index, channel, rate, buffer);
        }
    });
    let main = app.as_weak();
    midi_window.on_midi_refresh(move || {
        if let Some(app) = main.upgrade() {
            app.invoke_refresh_midi();
        }
    });
    let main = app.as_weak();
    midi_window.on_midi_connect(move |index| {
        if let Some(app) = main.upgrade() {
            app.invoke_connect_midi(index);
        }
    });
    let main = app.as_weak();
    midi_window.on_midi_disconnect(move || {
        if let Some(app) = main.upgrade() {
            app.invoke_disconnect_midi();
        }
    });
    let main = app.as_weak();
    midi_window.on_midi_learn(move |index, slot| {
        if let Some(app) = main.upgrade() {
            app.invoke_learn_midi(index, slot);
        }
    });
    let activity = Rc::new(Cell::new(Instant::now()));
    let preferences = match preferences {
        Ok(preferences) => preferences,
        Err(error) => {
            app.set_message(
                format!("Preferencias de pantalla: {error}. Se usan valores por defecto.").into(),
            );
            settings::DisplayPreferences::default()
        }
    };
    app.set_cover_idle_seconds(preferences.idle_seconds as i32);
    app.set_waveform_height(preferences.waveform_height as i32);
    app.set_show_playlists(preferences.show_playlists);
    app.set_show_library_bpm(preferences.show_library_bpm);
    app.set_low_memory_renderer(preferences.low_memory_renderer);
    let weak = preferences_window.as_weak();
    let main = app.as_weak();
    app.on_show_preferences(move || {
        if let (Some(window), Some(app)) = (weak.upgrade(), main.upgrade()) {
            open_preferences(&app, &window, 0);
        }
    });
    #[cfg(target_os = "macos")]
    mac_preferences::register(&app);
    #[cfg(target_os = "macos")]
    mac_preferences::install();
    let weak = preferences_window.as_weak();
    let main = app.as_weak();
    let preference_activity = activity.clone();
    preferences_window.on_apply(
        move |idle, size, hidden, show_playlists, show_library_bpm, low_memory_renderer| {
            let result = (|| -> Result<settings::DisplayPreferences, String> {
                let idle = idle
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| "Introduce segundos válidos")?;
                let height = if hidden {
                    0
                } else {
                    match size {
                        0 => 48,
                        1 => 126,
                        2 => 180,
                        _ => return Err("Selecciona un tamaño de onda válido".into()),
                    }
                };
                let mut preferences = settings::DisplayPreferences::from_values(idle, height)?;
                preferences.show_playlists = show_playlists;
                preferences.show_library_bpm = show_library_bpm;
                preferences.low_memory_renderer = low_memory_renderer;
                let path = preferences_path
                    .as_ref()
                    .ok_or("No se encuentra el directorio de preferencias")?;
                settings::write(path, &preferences.json())?;
                Ok(preferences)
            })();
            if let (Some(window), Some(app)) = (weak.upgrade(), main.upgrade()) {
                match result {
                    Ok(preferences) => {
                        let renderer_changed =
                            app.get_low_memory_renderer() != preferences.low_memory_renderer;
                        app.set_low_memory_renderer(preferences.low_memory_renderer);
                        app.set_cover_idle_seconds(preferences.idle_seconds as i32);
                        app.set_waveform_height(preferences.waveform_height as i32);
                        app.set_show_playlists(preferences.show_playlists);
                        app.set_show_library_bpm(preferences.show_library_bpm);
                        if !preferences.show_playlists && app.get_collection_index() >= 0 {
                            app.set_collection_index(-1);
                            app.set_collection_key("".into());
                            app.set_collection_label("Todas las pistas".into());
                            app.invoke_show_playlist(-1);
                        }
                        app.set_idle_cover_visible(false);
                        preference_activity.set(Instant::now());
                        window.set_message(if renderer_changed {
                            "Preferencias guardadas. Reinicia para cambiar el renderizador.".into()
                        } else {
                            "Preferencias guardadas.".into()
                        });
                    }
                    Err(error) => window.set_message(format!("Error: {error}").into()),
                }
            }
        },
    );
    let active_library = Rc::new(RefCell::new(None::<PathBuf>));
    let drop_library = active_library.clone();
    let dropped_paths = Rc::new(RefCell::new(None::<(PathBuf, Vec<PathBuf>)>));
    let drop_commands = commands.clone();
    let focused = Rc::new(Cell::new(true));
    let swallow_mouse_release = Rc::new(Cell::new(false));
    let swallow_key_release = Rc::new(Cell::new(false));
    let activity_event = activity.clone();
    let focus_event = focused.clone();
    let weak_event = app.as_weak();
    let search_needs_redraw = Rc::new(Cell::new(false));
    let search_redraw = search_needs_redraw.clone();
    #[cfg(target_os = "macos")]
    let command_key = Cell::new(false);
    app.window().on_winit_window_event(move |window, event| {
        if matches!(event, WindowEvent::RedrawRequested) && search_redraw.replace(false) {
            perf_mark("search-redraw-requested");
        }
        let Some(app) = weak_event.upgrade() else { return WinitWindowEventResult::Propagate };
        if let WindowEvent::DroppedFile(path) = event {
            if app.get_library_opening() {
                app.set_message("Espera a que se abra la biblioteca.".into());
                return WinitWindowEventResult::PreventDefault;
            }
            let Some(root) = drop_library.borrow().clone() else {
                app.set_message("Crea o selecciona una biblioteca antes de arrastrar loopers.".into());
                return WinitWindowEventResult::PreventDefault;
            };
            if app.get_importing() {
                app.set_message("Espera a que termine la importación actual.".into());
                return WinitWindowEventResult::PreventDefault;
            }
            if !is_dropped_looper(path) {
                app.set_message("Arrastra archivos SWF o EXE para importarlos.".into());
                return WinitWindowEventResult::PreventDefault;
            }
            let mut batch = dropped_paths.borrow_mut();
            let first = batch.is_none();
            let (expected, paths) = batch.get_or_insert_with(|| (root.clone(), Vec::new()));
            if expected != &root {
                app.set_message("La biblioteca cambió; vuelve a arrastrar los archivos.".into());
                return WinitWindowEventResult::PreventDefault;
            }
            if paths.len() >= 1024 {
                app.set_message("Demasiados archivos en una sola importación.".into());
                return WinitWindowEventResult::PreventDefault;
            }
            paths.push(path.clone());
            if first {
                let pending = dropped_paths.clone();
                let sender = drop_commands.clone();
                let weak = app.as_weak();
                let active = drop_library.clone();
                slint::Timer::single_shot(Duration::from_millis(100), move || {
                    let Some((root, paths)) = pending.borrow_mut().take() else { return };
                    let Some(app) = weak.upgrade() else { return };
                    if app.get_library_opening() || app.get_importing() || active.borrow().as_ref() != Some(&root) {
                        app.set_message("No se pudo iniciar la importación arrastrada.".into());
                        return;
                    }
                    if sender.send(Command::ImportDropped(root, paths)).is_err() {
                        app.set_message("No se pudo iniciar la importación.".into());
                    }
                });
            }
            return WinitWindowEventResult::PreventDefault;
        }
        #[cfg(target_os = "macos")]
        if let WindowEvent::ModifiersChanged(modifiers) = event {
            command_key.set(modifiers.state().super_key());
        }
        #[cfg(target_os = "macos")]
        if let WindowEvent::KeyboardInput { event, .. } = event {
            if command_key.get() && event.state == ElementState::Pressed && !event.repeat
                && matches!(&event.logical_key, slint::winit_030::winit::keyboard::Key::Character(key) if key == ",")
            {
                app.invoke_show_preferences();
                return WinitWindowEventResult::PreventDefault;
            }
        }
        if let WindowEvent::Focused(value) = event {
            if *value {
                window.with_winit_window(|native| native.set_theme(Some(Theme::Dark)));
                #[cfg(target_os = "macos")]
                Timer::single_shot(Duration::ZERO, mac_preferences::install);
            }
            focus_event.set(*value);
            activity_event.set(Instant::now());
            if !value {
                app.set_idle_cover_visible(false);
                app.invoke_cancel_track_drag();
            }
        }
        let active = matches!(event, WindowEvent::CursorMoved { .. } | WindowEvent::MouseInput { .. } |
            WindowEvent::MouseWheel { .. } | WindowEvent::KeyboardInput { .. } | WindowEvent::Touch(_));
        if active {
            activity_event.set(Instant::now());
            let visible = app.get_idle_cover_visible();
            if visible {
                app.set_idle_cover_visible(false);
                match event {
                    WindowEvent::MouseInput { state: ElementState::Pressed, .. } => swallow_mouse_release.set(true),
                    WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => swallow_key_release.set(true),
                    _ => {}
                }
                return WinitWindowEventResult::PreventDefault;
            }
            if matches!(event, WindowEvent::MouseInput { state: ElementState::Released, .. }) && swallow_mouse_release.replace(false) {
                return WinitWindowEventResult::PreventDefault;
            }
            if matches!(event, WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Released) && swallow_key_release.replace(false) {
                return WinitWindowEventResult::PreventDefault;
            }
        }
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                let position = position.to_logical::<f32>(window.scale_factor() as f64);
                app.invoke_move_track_drag(position.x, position.y);
            }
            WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => {
                perf_mark("click-handled");
                if app.get_track_dragging() {
                    // Let Slint release the pressed row before clearing drag state.
                    let weak = app.as_weak();
                    Timer::single_shot(Duration::ZERO, move || {
                        if let Some(app) = weak.upgrade() {
                            app.invoke_finish_track_drag();
                        }
                    });
                } else {
                    app.invoke_cancel_track_drag();
                }
            }
            WindowEvent::CursorLeft { .. } => app.invoke_cancel_track_drag(),
            _ => {}
        }
        WinitWindowEventResult::Propagate
    });
    let bpm_target: Rc<RefCell<Option<(PathBuf, i64)>>> = Rc::new(RefCell::new(None));
    let bpm_taps = Rc::new(RefCell::new(Vec::<std::time::Instant>::new()));
    let bpm_weak = bpm_window.as_weak();
    let main = app.as_weak();
    let target = bpm_target.clone();
    let taps = bpm_taps.clone();
    let send = commands.clone();
    app.on_adjust_track_bpm(move |key| {
        let (Some(app), Some(window), Ok(id)) =
            (main.upgrade(), bpm_weak.upgrade(), key.parse::<i64>())
        else {
            return;
        };
        let model = app.get_tracks();
        let row = model
            .as_any()
            .downcast_ref::<TrackModel>()
            .and_then(|model| model.position(id).and_then(|index| model.row_data(index)));
        if row.is_none() && app.get_active_key() != key {
            return;
        }
        let root = PathBuf::from(app.get_library_label().as_str());
        *target.borrow_mut() = Some((root.clone(), id));
        taps.borrow_mut().clear();
        if let Some(row) = row {
            window.set_track_title(row.title);
            window.set_bpm(if row.bpm == "—" { "".into() } else { row.bpm });
        } else {
            window.set_track_title(app.get_current_track());
            let bpm = app.get_track_bpm();
            window.set_bpm(if bpm > 0.0 {
                format!("{bpm:.1}").into()
            } else {
                "".into()
            });
        }
        window.set_message("Analizando el loop…".into());
        window.set_analyzing(true);
        show_settings(&app, &window);
        let _ = send.send(Command::AnalyzeBpm(root, id));
    });
    let weak = bpm_window.as_weak();
    bpm_window.on_tap(move || {
        let Some(window) = weak.upgrade() else { return };
        let now = std::time::Instant::now();
        let mut taps = bpm_taps.borrow_mut();
        let bpm = tap_tempo(&mut taps, now);
        if let Some(bpm) = bpm {
            window.set_bpm(format!("{bpm:.1}").into());
            window.set_message("Tempo calculado. Pulsa Guardar para aplicarlo.".into());
        } else if taps.len() >= 2 {
            window.set_message("El tempo debe estar entre 20 y 300 BPM.".into());
        } else {
            window.set_message("Sigue pulsando al ritmo.".into());
        }
    });
    let target = bpm_target.clone();
    let weak = bpm_window.as_weak();
    let send = commands.clone();
    bpm_window.on_analyze(move || {
        if let (Some((root, id)), Some(window)) = (target.borrow().clone(), weak.upgrade()) {
            window.set_analyzing(true);
            window.set_message("Analizando el loop…".into());
            let _ = send.send(Command::AnalyzeBpm(root, id));
        }
    });
    let weak = bpm_window.as_weak();
    bpm_window.on_scale(move |factor| {
        if let Some(window) = weak.upgrade() {
            match window.get_bpm().trim().replace(',', ".").parse::<f64>() {
                Ok(bpm) if bpm.is_finite() && (20.0..=300.0).contains(&(bpm * factor as f64)) => {
                    window.set_bpm(format!("{:.1}", bpm * factor as f64).into());
                }
                _ => window.set_message("El resultado debe estar entre 20 y 300 BPM.".into()),
            }
        }
    });
    let target = bpm_target.clone();
    let weak = bpm_window.as_weak();
    let send = commands.clone();
    bpm_window.on_save(move |value| {
        if let (Some((root, id)), Some(window)) = (target.borrow().clone(), weak.upgrade()) {
            match value.trim().replace(',', ".").parse::<f64>() {
                Ok(bpm) if bpm.is_finite() && (20.0..=300.0).contains(&bpm) => {
                    let _ = send.send(Command::SaveBpm(root, id, bpm));
                    window.set_message("Guardando…".into());
                }
                _ => window.set_message("Introduce un BPM entre 20 y 300.".into()),
            }
        }
    });
    let wake = Wake::new(app.as_weak());
    let (tx, updates) = UpdateSender::channel(Some(wake.clone()));
    let practice = match practice::Worker::spawn(tx.clone()) {
        Ok(worker) => Some(worker),
        Err(error) => {
            preferences_window
                .set_practice_message(format!("Historial no disponible: {error}").into());
            None
        }
    };
    let practice_send = practice.as_ref().map(|worker| worker.send.clone());
    let send = practice_send.clone();
    let stats_weak = practice_window.as_weak();
    practice_window.on_refresh(move || {
        if let Some(window) = stats_weak.upgrade() {
            window.set_entries(ModelRc::default());
            window.set_total("".into());
            window.set_active_days("".into());
            window.set_average("".into());
            window.set_scale_step(0);
            window.set_activity_fraction(0.0);
            window.set_best_day("".into());
            window.set_comparison("".into());
            window.set_selected_day(-1);
            let request = practice::Command::View {
                days: match window.get_days() {
                    30 => 30,
                    90 => 90,
                    _ => 7,
                },
                example: window.get_example(),
            };
            window.set_message(
                if send.as_ref().is_some_and(|send| send.send(request).is_ok()) {
                    "Cargando…".into()
                } else {
                    "Estadísticas no disponibles.".into()
                },
            );
        }
    });
    let weak = app.as_weak();
    let stats_weak = practice_window.as_weak();
    app.on_practice_stats(move || {
        if let (Some(app), Some(window)) = (weak.upgrade(), stats_weak.upgrade()) {
            show_settings(&app, &window);
            window.invoke_refresh();
        }
    });
    let send = practice_send.clone();
    let preference_weak = preferences_window.as_weak();
    preferences_window.on_change_practice(move |enabled| {
        if let Some(window) = preference_weak.upgrade() {
            if send
                .as_ref()
                .is_some_and(|send| send.send(practice::Command::Enable(enabled)).is_ok())
            {
                window.set_practice_available(false);
            } else {
                window.set_practice_message("Historial no disponible.".into());
            }
        }
    });
    let send = practice_send.clone();
    let preference_weak = preferences_window.as_weak();
    preferences_window.on_clear_practice(move || {
        if rfd::MessageDialog::new()
            .set_title("Borrar historial de práctica")
            .set_description("Se borrará el tiempo registrado de todos los días. Esta acción no se puede deshacer.")
            .set_buttons(rfd::MessageButtons::YesNo)
            .show() == rfd::MessageDialogResult::Yes
        {
            if let Some(window) = preference_weak.upgrade() {
                if send.as_ref().is_some_and(|send| send.send(practice::Command::Clear).is_ok()) {
                    window.set_practice_available(false);
                } else {
                    window.set_practice_message("Historial no disponible.".into());
                }
            }
        }
    });
    let output_updates = tx.clone();
    let midi_updates = tx.clone();
    let (midi_commands, midi_rx) = mpsc::channel();
    let midi_send = midi_commands.clone();
    midi_window.on_midi_cancel_learn(move || {
        let _ = midi_send.send(midi::MidiCommand::CancelLearn);
    });
    let midi_send = midi_commands.clone();
    midi_window.window().on_close_requested(move || {
        let _ = midi_send.send(midi::MidiCommand::CancelLearn);
        slint::CloseRequestResponse::HideWindow
    });
    let midi_send = midi_commands.clone();
    midi_window.on_midi_import_map(move || {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Mapa MIDI", &["json"])
            .pick_file()
        {
            let _ = midi_send.send(midi::MidiCommand::Import(path));
        }
    });
    let midi_send = midi_commands.clone();
    midi_window.on_midi_export_map(move || {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Mapa MIDI", &["json"])
            .set_file_name("olooper-midi-map.json")
            .save_file()
        {
            let _ = midi_send.send(midi::MidiCommand::Export(path));
        }
    });
    let midi_send = midi_commands.clone();
    midi_window.on_midi_clear(move |index, slot| {
        if let Ok(index) = usize::try_from(index) {
            if let Ok(slot) = usize::try_from(slot) {
                let _ = midi_send.send(midi::MidiCommand::Clear(index, slot));
            }
        }
    });
    let midi_send = midi_commands.clone();
    midi_window.on_midi_toggle_encoder_reverse(move |slot| {
        if let Ok(slot) = usize::try_from(slot) {
            let _ = midi_send.send(midi::MidiCommand::ToggleEncoderReverse(slot));
        }
    });
    let main = app.as_weak();
    let midi_send = midi_commands.clone();
    preferences_window.on_tab_changed(move |tab| {
        if tab != 2 {
            let _ = midi_send.send(midi::MidiCommand::CancelLearn);
        }
        if let Some(app) = main.upgrade() {
            match tab {
                1 => app.invoke_refresh_outputs(),
                2 => app.invoke_refresh_midi(),
                _ => {}
            }
        }
    });
    let midi_transport = commands.clone();
    std::thread::spawn(move || midi::worker(midi_rx, midi_transport, midi_updates));
    let _ = midi_commands.send(midi::MidiCommand::Refresh);
    let audio_wake = Arc::new(commands.clone());
    let audio_wake_weak = Arc::downgrade(&audio_wake);
    let engine = player::spawn_with_load_notification(move || {
        if let Some(sender) = audio_wake_weak.upgrade() {
            let _ = sender.send(Command::AudioLoadChanged);
        }
    });
    let worker_wake = Arc::downgrade(&audio_wake);
    std::thread::spawn(move || worker(rx, tx, engine, worker_wake, practice_send));
    let preferences_dir = settings::directory();
    let remembered = match preferences_dir
        .as_deref()
        .map(settings::last_library)
        .transpose()
    {
        Ok(path) => path.flatten(),
        Err(error) => {
            app.set_message(format!("No se pudo leer la última biblioteca: {error}").into());
            None
        }
    };
    let mut remembered = remembered;
    if let Some(path) = startup_library(remembered.clone(), settings::portable_library()) {
        if commands.send(Command::Open(path)).is_ok() {
            app.set_library_opening(true);
        } else {
            app.set_message("No se pudo iniciar la apertura de la biblioteca.".into());
        }
    }
    if let Some(path) = settings::directory().map(|p| p.join("audio.json")) {
        match settings::read(&path) {
            Ok(Some(value)) => {
                if let Some(selection) = parse_output_preferences(&value) {
                    let _ = commands.send(Command::SetOutput(selection));
                } else {
                    let _ = output_updates.send(Update::Error(
                        "Preferencias de audio inválidas; se usará la salida predeterminada."
                            .into(),
                    ));
                }
            }
            Ok(None) => {}
            Err(error) => {
                let _ = output_updates.send(Update::Error(format!(
                    "No se pudieron leer las preferencias de audio: {error}"
                )));
            }
        }
    }
    let midi_ids = Rc::new(RefCell::new(Vec::<String>::new()));
    let midi_output_ids = Rc::new(RefCell::new(Vec::<String>::new()));
    let ids = midi_output_ids.clone();
    let midi_send = midi_commands.clone();
    midi_window.on_midi_connect_output(move |index| {
        if index == 0 {
            let _ = midi_send.send(midi::MidiCommand::ConnectOutput(None));
        } else if let Some(id) = usize::try_from(index - 1)
            .ok()
            .and_then(|i| ids.borrow().get(i).cloned())
        {
            let _ = midi_send.send(midi::MidiCommand::ConnectOutput(Some(id)));
        }
    });
    let midi_send = midi_commands.clone();
    app.on_refresh_midi(move || {
        let _ = midi_send.send(midi::MidiCommand::Refresh);
    });
    let ids = midi_ids.clone();
    let midi_send = midi_commands.clone();
    app.on_connect_midi(move |index| {
        if let Some(id) = usize::try_from(index)
            .ok()
            .and_then(|i| ids.borrow().get(i).cloned())
        {
            let _ = midi_send.send(midi::MidiCommand::Connect(id));
        }
    });
    let midi_send = midi_commands.clone();
    app.on_disconnect_midi(move || {
        let _ = midi_send.send(midi::MidiCommand::Disconnect);
    });
    app.on_learn_midi(move |index, slot| {
        if let (Ok(index), Ok(slot)) = (usize::try_from(index), usize::try_from(slot)) {
            let _ = midi_commands.send(midi::MidiCommand::Learn(index, slot));
        }
    });
    let output_names = Rc::new(RefCell::new(Vec::<String>::new()));
    let output_devices = Rc::new(RefCell::new(Vec::<player::AudioOutputDevice>::new()));
    let active_output = Rc::new(RefCell::new(player::OutputSelection::default()));
    let output_choices = Rc::new(OutputChoices::attach(&preferences_window));
    let choices = output_choices.clone();
    let available = output_devices.clone();
    let weak_audio = audio_window.as_weak();
    audio_window.on_audio_device_changed(move |index| {
        let (pairs, rates, buffers) = audio_capabilities(&available.borrow(), index);
        if let Some(window) = weak_audio.upgrade() {
            let pair_index = if pairs.is_empty() { -1 } else { 0 };
            choices.set_audio_options(pairs, rates, buffers);
            window.set_pair_index(pair_index);
            window.set_rate_index(0);
            window.set_buffer_index(0);
            window.invoke_sync_audio_labels();
        }
    });
    app.on_refresh_outputs(move || {
        let tx = output_updates.clone();
        std::thread::spawn(move || match player::list_output_devices() {
            Ok(devices) => {
                let _ = tx.send(Update::OutputDevices(devices));
            }
            Err(error) => {
                let _ = tx.send(Update::Error(error));
            }
        });
    });
    let names = output_names.clone();
    let send = commands.clone();
    let weak = app.as_weak();
    let weak_audio = audio_window.as_weak();
    app.on_apply_output(move |index, channel, rate, buffer| {
        match output_selection(
            &names.borrow(),
            index,
            channel.as_str(),
            rate.as_str(),
            buffer.as_str(),
        ) {
            Ok(selection) => {
                let _ = send.send(Command::SetOutput(selection));
            }
            Err(error) => {
                if let Some(window) = weak_audio.upgrade() {
                    window.set_audio_message(error.clone().into());
                }
                if let Some(app) = weak.upgrade() {
                    app.set_message(error.into());
                }
            }
        }
    });
    let names = output_names.clone();
    let send = commands.clone();
    let weak = app.as_weak();
    let weak_audio = audio_window.as_weak();
    app.on_test_output(move |index, channel, rate, buffer| {
        match output_selection(
            &names.borrow(),
            index,
            channel.as_str(),
            rate.as_str(),
            buffer.as_str(),
        ) {
            Ok(selection) => {
                let _ = send.send(Command::TestOutput(selection));
            }
            Err(error) => {
                if let Some(window) = weak_audio.upgrade() {
                    window.set_audio_message(error.clone().into());
                }
                if let Some(app) = weak.upgrade() {
                    app.set_message(error.into());
                }
            }
        }
    });

    let send = commands.clone();
    app.on_choose_library(move || {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Selecciona una biblioteca existente")
            .pick_folder()
        {
            let _ = send.send(Command::Open(path));
        }
    });
    let send = commands.clone();
    app.on_create_library(move || {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Selecciona una carpeta vacía para la biblioteca")
            .pick_folder()
        {
            let answer = rfd::MessageDialog::new()
                .set_title("Crear biblioteca")
                .set_description(format!(
                    "Se crearán archivos de biblioteca en:\n{}\n\n¿Continuar?",
                    path.display()
                ))
                .set_buttons(rfd::MessageButtons::YesNo)
                .show();
            if answer == rfd::MessageDialogResult::Yes {
                let _ = send.send(Command::Create(path));
            }
        }
    });
    let send = commands.clone();
    let weak = app.as_weak();
    let audio_weak = audio_window.as_weak();
    let midi_weak = midi_window.as_weak();
    app.on_import_files(move || {
        if !weak.upgrade().is_some_and(|app| can_import(&app)) {
            return;
        }
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("Importar loopers o audio")
            .add_filter(
                "Loopers y audio",
                &[&["swf", "exe"][..], AUDIO_EXTENSIONS].concat(),
            )
            .pick_files()
        {
            let has_container = paths.iter().any(|path| is_dropped_looper(path));
            let Some((extract, copy)) = (if has_container {
                ask_import_options()
            } else {
                Some((false, false))
            }) else {
                return;
            };
            if let Some(app) = weak.upgrade().filter(can_import) {
                app.set_message("Preparando importación…".into());
                let _ = send.send(Command::ImportConfigured(paths, extract, copy));
            }
        }
    });
    #[cfg(target_os = "macos")]
    {
        let send = commands.clone();
        let weak = app.as_weak();
        app.on_import_mixed(move || {
            if !weak.upgrade().is_some_and(|app| can_import(&app)) {
                return;
            }
            let extensions = [&["swf", "exe"][..], AUDIO_EXTENSIONS].concat();
            let Some(paths) = mac_import::pick_files_and_folders(&extensions) else {
                return;
            };
            let options = if paths
                .iter()
                .any(|p| is_import_folder(p) || is_dropped_looper(p))
            {
                ask_import_options()
            } else {
                Some((false, false))
            };
            if let (Some((extract, copy)), Some(app)) = (options, weak.upgrade().filter(can_import))
            {
                app.set_message("Preparando importación…".into());
                let _ = send.send(Command::ImportConfigured(paths, extract, copy));
            }
        });
    }
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_import_folder(move || {
        if !weak.upgrade().is_some_and(|app| can_import(&app)) {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Selecciona una carpeta de loopers")
            .pick_folder()
        {
            let Some((extract, copy)) = ask_import_options() else {
                return;
            };
            if let Some(app) = weak.upgrade().filter(can_import) {
                app.set_message("Buscando loopers en la carpeta…".into());
                let _ = send.send(Command::ImportConfigured(vec![path], extract, copy));
            }
        }
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_import_tablist(move |url| {
        if let Some(app) = weak.upgrade().filter(can_import) {
            if url.trim().is_empty() {
                return;
            }
            app.set_message("Preparando importación de Tablist…".into());
            let _ = send.send(Command::ImportTablist(url.trim().to_owned()));
        }
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_import_random_tablist(move || {
        if let Some(app) = weak.upgrade().filter(can_import) {
            app.set_message("Buscando un looper aleatorio en Tablist…".into());
            let _ = send.send(Command::ImportRandomTablist);
        }
    });
    let send = commands.clone();
    app.on_export_track(move |key| {
        let Ok(id) = key.parse() else { return };
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("Exportar audio a carpeta")
            .pick_folder()
        {
            let _ = send.send(Command::ExportTrack(id, folder));
        }
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_convert_track(move |key| {
        let (Ok(id), Some(app)) = (key.parse(), weak.upgrade()) else { return };
        if app.get_importing() {
            return;
        }
        let confirmation = rfd::MessageDialog::new()
            .set_title("Convertir WAV a MP3")
            .set_description("Se convertirá a MP3 de 320 kbps. Tras verificar el MP3 se sustituirá el WAV administrado, conservando el archivo fuente original.")
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if confirmation == rfd::MessageDialogResult::Yes && send.send(Command::ConvertTrack(id)).is_ok() {
            app.set_importing(true);
            app.set_message("Convirtiendo WAV a MP3…".into());
        }
    });
    let send = commands.clone();
    app.on_set_cue(move |key, slot, position| {
        if let Ok(id) = key.parse() {
            let _ = send.send(Command::SetCue(id, i64::from(slot), position));
        }
    });
    let send = commands.clone();
    app.on_jump_cue(move |slot| {
        let _ = send.send(Command::JumpCue(i64::from(slot)));
    });
    let send = commands.clone();
    app.on_clear_cue(move |slot| {
        let _ = send.send(Command::ClearCue(i64::from(slot)));
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_search_tablist(move |query, offset| {
        if let Some(app) = weak.upgrade() {
            if app.get_tablist_searching() {
                return;
            }
            app.set_tablist_searching(true);
            app.set_tablist_message("Buscando en Tablist…".into());
            let _ = send.send(Command::SearchTablist(
                query.trim().into(),
                offset.max(0) as usize,
            ));
        }
    });
    let send = commands.clone();
    app.on_select_track(move |key| {
        if let Ok(id) = key.parse() {
            let _ = send.send(Command::Load(id));
        }
    });
    let search_timer = Timer::default();
    let send = commands.clone();
    let latest_search = Arc::new(AtomicU64::new(0));
    app.on_search_tracks(move |text| {
        perf_mark("search-edited");
        let revision = SearchRevision::next(&latest_search);
        let send = send.clone();
        search_timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(45),
            move || {
                perf_mark("search-dispatched");
                let _ = send.send(Command::Search(text.to_string(), revision.clone()));
            },
        );
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_show_playlist(move |index| {
        if let Some(app) = weak.upgrade() {
            app.set_keyboard_track(-1);
        }
        let _ = send.send(Command::Playlist(if index < 0 {
            None
        } else {
            Some(index as usize)
        }));
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_show_favorites(move || {
        if let Some(app) = weak.upgrade() {
            app.set_keyboard_track(-1);
        }
        let _ = send.send(Command::Favorites);
    });
    let send = commands.clone();
    app.on_toggle_favorite(move |key| {
        if let Ok(id) = key.parse() {
            let _ = send.send(Command::ToggleFavorite(id));
        }
    });
    let send = commands.clone();
    app.on_toggle_current_favorite(move || {
        let _ = send.send(Command::ToggleCurrentFavorite);
    });
    let send = commands.clone();
    app.on_move_playlist_track(move |key, direction| {
        if let Ok(id) = key.parse() {
            let _ = send.send(Command::MovePlaylistTrack(id, direction));
        }
    });
    let send = commands.clone();
    app.on_cancel_import(move || {
        let _ = send.send(Command::CancelImport);
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_show_looper(move |key| {
        if let Some(app) = weak.upgrade() {
            app.set_keyboard_track(-1);
        }
        let _ = send.send(Command::Looper(key.to_string()));
    });
    let send = commands.clone();
    app.on_delete_track(move |key| {
        let Ok(id) = key.parse() else { return };
        let choice = rfd::MessageDialog::new()
            .set_title("Eliminar pista")
            .set_description("¿Eliminar de la biblioteca también los archivos gestionados que ya no se utilicen?\n\nSí: eliminar archivos gestionados. No: conservar archivos. Cancelar: no hacer cambios.\nLos archivos originales externos nunca se borran.")
            .set_buttons(rfd::MessageButtons::YesNoCancel).show();
        let files = match choice { rfd::MessageDialogResult::Yes => true, rfd::MessageDialogResult::No => false, _ => return };
        let _ = send.send(Command::DeleteTrack(id, files));
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_delete_looper(move |key| {
        let Some(app) = weak.upgrade() else { return };
        let loopers = app.get_loopers();
        let downloaded = (0..loopers.row_count())
            .filter_map(|index| loopers.row_data(index))
            .find(|row| row.key == key)
            .is_some_and(|row| row.downloaded);
        if downloaded {
            let choice = rfd::MessageDialog::new()
                .set_title("Eliminar looper")
                .set_description("¿Eliminar este looper y sus audios gestionados de la biblioteca? La carpeta se eliminará si queda vacía. Esta acción no se puede deshacer.\n\nLos archivos originales externos y cualquier contenido ajeno se conservan.")
                .set_buttons(rfd::MessageButtons::YesNo).show();
            if choice == rfd::MessageDialogResult::Yes {
                let _ = send.send(Command::DeleteLooper(key.to_string(), true));
            }
            return;
        }
        let choice = rfd::MessageDialog::new()
            .set_title("Eliminar looper")
            .set_description("¿Eliminar de la biblioteca también los archivos gestionados que ya no se utilicen?\n\nSí: eliminar archivos gestionados. No: conservar archivos. Cancelar: no hacer cambios.\nLos archivos originales externos nunca se borran.")
            .set_buttons(rfd::MessageButtons::YesNoCancel).show();
        let files = match choice { rfd::MessageDialogResult::Yes => true, rfd::MessageDialogResult::No => false, _ => return };
        let _ = send.send(Command::DeleteLooper(key.to_string(), files));
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_delete_playlist(move |index| {
        if index < 0 {
            return;
        }
        let choice = rfd::MessageDialog::new()
            .set_title("Eliminar playlist")
            .set_description("¿Eliminar esta playlist? Las pistas y archivos se conservarán.")
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if choice == rfd::MessageDialogResult::Yes {
            if let Some(app) = weak.upgrade() {
                app.set_collection_index(-1);
                app.set_collection_key("".into());
                app.set_collection_label("Todas las pistas".into());
            }
            let _ = send.send(Command::DeletePlaylist(index as usize));
        }
    });
    let send = commands.clone();
    app.on_create_playlist(move |name| {
        let _ = send.send(Command::CreatePlaylist(name.to_string()));
    });
    let send = commands.clone();
    app.on_add_to_playlist(move |index| {
        let _ = send.send(Command::AddToPlaylist(index as usize));
    });
    let send = commands.clone();
    app.on_navigate_track(move |direction| {
        let _ = send.send(Command::Navigate(direction));
    });
    let weak = app.as_weak();
    app.on_navigate_library(move |direction| {
        let Some(app) = weak.upgrade() else { return };
        let row = app.get_keyboard_track();
        if row >= 0 {
            match direction {
                -2 => app.set_keyboard_track(-1),
                -1 | 1 => {
                    let count = app.get_tracks().row_count() as i32;
                    if count > 0 {
                        app.set_keyboard_track((row + direction).rem_euclid(count));
                    }
                }
                2 => {
                    if let Some(track) = app.get_tracks().row_data(row as usize) {
                        app.invoke_select_track(track.key);
                    }
                }
                _ => {}
            }
            return;
        }
        if direction == 2 {
            if app.get_tracks().row_count() > 0 {
                app.set_keyboard_track(0);
            }
            return;
        }
        if direction != -1 && direction != 1 {
            return;
        }
        let playlists = app.get_playlists();
        let playlist_count = if app.get_show_playlists() {
            playlists.row_count()
        } else {
            0
        };
        let loopers = app.get_loopers();
        let current = match app.get_collection_index() {
            -1 => 0,
            -2 => 1,
            -3 => (0..loopers.row_count())
                .find(|&i| {
                    loopers
                        .row_data(i)
                        .is_some_and(|l| l.key == app.get_collection_key())
                })
                .map(|i| 2 + playlist_count + i)
                .unwrap_or(0),
            n if n >= 0 => 2 + n as usize,
            _ => 0,
        };
        let total = 2 + playlist_count + loopers.row_count();
        let next = (current as i32 + direction).clamp(0, total as i32 - 1) as usize;
        app.set_keyboard_looper(
            next.checked_sub(2 + playlist_count)
                .map_or(-1, |i| i as i32),
        );
        if next == 0 {
            app.set_collection_index(-1);
            app.set_collection_key("".into());
            app.set_collection_label("Todas las pistas".into());
            app.invoke_show_playlist(-1);
        } else if next == 1 {
            app.set_collection_index(-2);
            app.set_collection_key("".into());
            app.set_collection_label("Favoritas".into());
            app.invoke_show_favorites();
        } else if next < 2 + playlist_count {
            let index = next - 2;
            if let Some(name) = playlists.row_data(index) {
                app.set_collection_index(index as i32);
                app.set_collection_key("".into());
                app.set_collection_label(name);
                app.invoke_show_playlist(index as i32);
            }
        } else if let Some(looper) = loopers.row_data(next - 2 - playlist_count) {
            app.set_collection_index(-3);
            app.set_collection_key(looper.key.clone());
            app.set_collection_label(looper.title);
            app.invoke_show_looper(looper.key);
        }
    });
    let send = commands.clone();
    app.on_play_track(move || {
        let _ = send.send(Command::Play);
    });
    let send = commands.clone();
    app.on_pause_track(move || {
        let _ = send.send(Command::Pause);
    });
    let send = commands.clone();
    app.on_stop_track(move || {
        let _ = send.send(Command::Stop);
    });
    let send = commands.clone();
    app.on_volume_change(move |value| {
        let _ = send.send(Command::Volume(value));
    });
    let send = commands.clone();
    app.on_adjust_speed(move |delta| {
        let _ = send.send(Command::AdjustSpeed(delta));
    });
    let send = commands.clone();
    app.on_toggle_loop(move || {
        let _ = send.send(Command::ToggleLoop);
    });
    let send = commands.clone();
    app.on_toggle_pitch_lock(move || {
        let _ = send.send(Command::TogglePitchLock);
    });
    let send = commands.clone();
    app.on_mark_loop_start(move || {
        let _ = send.send(Command::LoopStart);
    });
    let send = commands.clone();
    app.on_mark_loop_end(move || {
        let _ = send.send(Command::LoopEnd);
    });
    let send = commands.clone();
    app.on_random_now(move || {
        let _ = send.send(Command::RandomNow);
    });
    let send = commands.clone();
    app.on_configure_random(move |minutes| {
        let _ = send.send(Command::ConfigureRandom(if minutes == 0 {
            None
        } else {
            Some(minutes as u64)
        }));
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_configure_custom_random(move |text| match text.parse::<u64>() {
        Ok(minutes) if (1..=1440).contains(&minutes) => {
            let _ = send.send(Command::ConfigureRandom(Some(minutes)));
        }
        _ => {
            if let Some(app) = weak.upgrade() {
                app.set_message("El intervalo debe ser un número de 1 a 1440 minutos.".into());
            }
        }
    });
    let send = commands.clone();
    let weak = app.as_weak();
    app.on_configure_round_guide(move |text| match text.parse::<u32>() {
        Ok(bars) if (1..=128).contains(&bars) => {
            let _ = send.send(Command::ConfigureRounds(bars));
        }
        _ => {
            if let Some(app) = weak.upgrade() {
                app.set_message("Los compases deben estar entre 1 y 128.".into());
            }
        }
    });
    let send = commands.clone();
    app.on_disable_round_guide(move || {
        let _ = send.send(Command::ConfigureRounds(0));
    });
    let round_preferences = preferences_dir.as_ref().map(|dir| dir.join("rounds.json"));
    let mut round_interval = round_preferences
        .as_deref()
        .and_then(|path| settings::read(path).ok().flatten())
        .and_then(|value| value.as_u64())
        .filter(|bars| (1..=128).contains(bars))
        .unwrap_or(16) as u32;
    app.set_round_guide_input(round_interval.to_string().into());
    let send = commands.clone();
    let startup_round_interval = round_interval;
    app.on_toggle_round_guide(move || {
        let _ = send.send(Command::ToggleRounds(startup_round_interval));
    });
    let send = commands.clone();
    app.on_seek_track(move |position| {
        let _ = send.send(Command::Seek(position));
    });

    app.on_seek_relative(move |delta| {
        let _ = commands.send(Command::SeekRelative(delta));
    });

    let practice_elapsed = std::rc::Rc::new(std::cell::Cell::new(Duration::ZERO));
    let practice_last = std::rc::Rc::new(std::cell::Cell::new(Instant::now()));
    let reset_elapsed = practice_elapsed.clone();
    let reset_last = practice_last.clone();
    let reset_weak = app.as_weak();
    app.on_reset_practice(move || {
        reset_elapsed.set(Duration::ZERO);
        reset_last.set(Instant::now());
        if let Some(app) = reset_weak.upgrade() {
            app.set_practice_time("00:00".into());
        }
    });

    let weak = app.as_weak();
    let timer = std::rc::Rc::new(Timer::default());
    let timer_weak = std::rc::Rc::downgrade(&timer);
    let mut generation = None;
    let mut playhead = playhead::Playhead::default();
    let mut shown_clock = None;
    let mut shown_output_config = None;
    let mut shown_practice_seconds = 0;
    let mut shown_error = None;
    let mut looper_generation = 0;
    let mut tablist_source_paths: Vec<String> = Vec::new();
    let bpm_weak = bpm_window.as_weak();
    let import_weak = import_window.as_weak();
    let missing_weak = missing_window.as_weak();
    let batch_weak = batch_window.as_weak();
    let mut import_report_open = false;
    let mut import_cancelled = false;
    let animation_weak = weak.clone();
    let stats_weak = practice_window.as_weak();
    let mut refresh = move || {
        let Some(app) = weak.upgrade() else { return };
        let now = Instant::now();
        let previous = practice_last.replace(now);
        if app.get_playing() {
            practice_elapsed.set(practice_elapsed.get() + now.saturating_duration_since(previous));
        }
        let seconds = practice_elapsed.get().as_secs();
        if seconds != shown_practice_seconds {
            shown_practice_seconds = seconds;
            app.set_practice_time(format!("{:02}:{:02}", seconds / 60, seconds % 60).into());
        }
        let visible_preferences = audio_weak
            .upgrade()
            .filter(|window| window.window().is_visible());
        let eligible = focused.get()
            && app.get_playing()
            && app.get_loaded()
            && !app.get_tablist_open()
            && visible_preferences.is_none()
            && !app.get_importing()
            && app.get_cover_image().size().width > 0;
        if !eligible {
            activity.set(now);
            if app.get_idle_cover_visible() {
                app.set_idle_cover_visible(false);
            }
        } else if !app.get_idle_cover_visible()
            && app.get_cover_idle_seconds() > 0
            && now.saturating_duration_since(activity.get())
                >= Duration::from_secs(app.get_cover_idle_seconds() as u64)
        {
            app.set_idle_cover_visible(true);
        }
        let mut latest_status = None;
        let mut batch_full = false;
        for (index, update) in updates.try_iter().take(64).enumerate() {
            batch_full = index == 63;
            let search_update = matches!(&update, Update::SearchTracks(..));
            match update {
                Update::PracticeStreak(days) => app.set_practice_streak(days),
                Update::PracticeSettings(enabled, available, error) => {
                    if let Some(window) = stats_weak.upgrade() {
                        window.set_recording_status(
                            match (available, enabled) {
                                (false, _) => "Historial no disponible",
                                (true, true) => "Registro activo",
                                (true, false) => "Registro desactivado · Preferencias → Práctica",
                            }
                            .into(),
                        );
                    }
                    if let Some(window) = audio_weak.upgrade() {
                        window.set_record_practice(enabled);
                        window.set_practice_available(available);
                        window.set_practice_message(
                            match error {
                                Some(error) => format!("Error de historial: {error}"),
                                None if enabled => "Registro activo.".into(),
                                None => "Registro desactivado.".into(),
                            }
                            .into(),
                        );
                    }
                }
                Update::PracticeCleared(error) => {
                    if let Some(window) = audio_weak.upgrade() {
                        window.set_practice_available(true);
                        window.set_practice_message(
                            match error.as_ref() {
                                Some(error) => format!("No se pudo borrar: {error}"),
                                None => "Historial borrado.".into(),
                            }
                            .into(),
                        );
                    }
                    if error.is_none() {
                        if let Some(window) = stats_weak
                            .upgrade()
                            .filter(|w| w.window().is_visible() && !w.get_example())
                        {
                            window.invoke_refresh();
                        }
                    }
                }
                Update::PracticeView(days, example, result) => {
                    if let Some(window) = stats_weak.upgrade().filter(|w| {
                        w.window().is_visible()
                            && w.get_days() == days as i32
                            && w.get_example() == example
                    }) {
                        match result {
                            Ok(view) => practice::show_view(&window, view),
                            Err(error) => window.set_message(error.into()),
                        }
                    }
                }
                Update::Library(path, tracks) => {
                    let mut remembered_error = None;
                    if active_library.borrow().as_ref() != Some(&path) {
                        if let Some(preferences) = preferences_dir
                            .as_ref()
                            .filter(|_| remembered.as_ref() != Some(&path))
                        {
                            match settings::remember_library(preferences, &path) {
                                Ok(()) => remembered = Some(path.clone()),
                                Err(error) => remembered_error = Some(error),
                            }
                        }
                        *active_library.borrow_mut() = Some(path.clone());
                        batch_missing.borrow_mut().clear();
                        if let Some(window) = batch_weak.upgrade() {
                            update_missing_rows(&window, &[]);
                            window.set_status("Sin reanálisis para esta biblioteca.".into());
                            window.set_detail("".into());
                            window.set_progress(0.0);
                            let _ = window.hide();
                        }
                    }
                    missing_target.borrow_mut().take();
                    if let Some(window) = missing_weak.upgrade() {
                        let _ = window.hide();
                    }
                    *bpm_target.borrow_mut() = None;
                    if let Some(window) = bpm_weak.upgrade() {
                        let _ = window.hide();
                    }
                    playhead = Default::default();
                    generation = None;
                    latest_status = None;
                    app.set_library_label(path.to_string_lossy().as_ref().into());
                    app.set_keyboard_track(-1);
                    app.set_keyboard_looper(-1);
                    app.set_library_open(true);
                    app.set_track_count(tracks.len() as i32);
                    app.set_tracks(ModelRc::new(TrackModel::new(tracks)));
                    perf_mark("library-ready");
                    app.set_current_track("Selecciona una pista".into());
                    app.set_wave_image(slint::Image::default());
                    app.set_cover_image(slint::Image::default());
                    app.set_cue_markers(ModelRc::default());
                    app.set_active_key("".into());
                    app.set_collection_index(-1);
                    app.set_collection_key("".into());
                    app.set_collection_label("Todas las pistas".into());
                    app.set_message(match remembered_error {
                        Some(error) => {
                            format!("Biblioteca abierta, pero no se pudo recordar: {error}").into()
                        }
                        None => "Biblioteca abierta. Selecciona una pista.".into(),
                    });
                }
                Update::LibraryOpening(opening) => app.set_library_opening(opening),
                Update::MissingAudio(root, track) => {
                    if let Some(window) = missing_weak.upgrade() {
                        if !window.get_restoring() || missing_target.borrow().is_none() {
                            let file = bpm_batch::MissingFile {
                                track,
                                source: false,
                            };
                            show_missing_file(&app, &window, &file);
                            *missing_target.borrow_mut() = Some((root, file));
                        }
                    }
                }
                Update::AudioRestored(root, id, source, result) => {
                    let current = missing_target
                        .borrow()
                        .as_ref()
                        .is_some_and(|(path, file)| {
                            *path == root && file.track.id == id && file.source == source
                        });
                    match result {
                        Ok(()) => {
                            let mut entries = batch_missing.borrow_mut();
                            let container = missing_target
                                .borrow()
                                .as_ref()
                                .filter(|_| current)
                                .map(|(_, file)| file.clone())
                                .or_else(|| {
                                    entries
                                        .iter()
                                        .find(|file| file.track.id == id && file.source == source)
                                        .cloned()
                                });
                            entries.retain(|file| {
                                !(file.track.id == id && file.source == source
                                    || container.as_ref().is_some_and(|restored| {
                                        file.path() == restored.path()
                                            && file.track.source_hash == restored.track.source_hash
                                    }))
                            });
                            if let Some(window) = batch_weak.upgrade() {
                                update_missing_rows(&window, &entries);
                            }
                            app.set_message(
                                "Archivo localizado. Ya puedes reproducir la pista.".into(),
                            );
                            if current {
                                missing_target.borrow_mut().take();
                                if let Some(window) = missing_weak.upgrade() {
                                    window.set_restoring(false);
                                    let _ = window.hide();
                                }
                            }
                        }
                        Err(error) => {
                            let message = format!("No se pudo restaurar: {error}");
                            if current {
                                if let Some(window) = missing_weak.upgrade() {
                                    window.set_restoring(false);
                                    window.set_status(message.as_str().into());
                                }
                            }
                            app.set_message(message.into());
                        }
                    }
                }
                Update::MissingRemoved(id, hash) => {
                    let mut entries = batch_missing.borrow_mut();
                    entries.retain(|file| {
                        file.track.id != id && hash.as_ref() != Some(&file.track.source_hash)
                    });
                    if let Some(window) = batch_weak.upgrade() {
                        update_missing_rows(&window, &entries);
                    }
                }
                Update::SearchTracks(_, ref revision) if !revision.is_current() => {}
                Update::Tracks(tracks) | Update::SearchTracks(tracks, _) => {
                    let selected = usize::try_from(app.get_keyboard_track())
                        .ok()
                        .and_then(|i| app.get_tracks().row_data(i))
                        .and_then(|row| row.key.parse().ok())
                        .and_then(|id| tracks.position(id));
                    app.set_track_count(tracks.len() as i32);
                    app.set_tracks(ModelRc::new(TrackModel::new(tracks)));
                    app.set_keyboard_track(selected.map_or(-1, |i| i as i32));
                    perf_mark("rows-ready");
                    if search_update && PERF_START.get().is_some() {
                        search_needs_redraw.set(true);
                        app.window().request_redraw();
                    }
                }
                Update::TrackChanged(index, row) => {
                    let model = app.get_tracks();
                    if let (Some(model), Ok(id)) =
                        (model.as_any().downcast_ref::<TrackModel>(), row.key.parse())
                    {
                        model.row_changed(index, id);
                    }
                }
                Update::Playlists(lists) => {
                    app.set_playlists(ModelRc::new(VecModel::from(
                        lists
                            .into_iter()
                            .map(SharedString::from)
                            .collect::<Vec<_>>(),
                    )));
                }
                Update::Loopers(epoch, groups) => {
                    looper_generation = epoch;
                    app.set_loopers(ModelRc::new(VecModel::from(
                        groups
                            .into_iter()
                            .map(|group| LooperRow {
                                key: group.key.into(),
                                title: group.title.into(),
                                count: group.count,
                                downloaded: group.downloaded,
                                cover: Default::default(),
                            })
                            .collect::<Vec<_>>(),
                    )));
                }
                Update::LooperCover(epoch, index, pixels) if epoch == looper_generation => {
                    let model = app.get_loopers();
                    if let Some(mut row) = model.row_data(index) {
                        row.cover =
                            slint::Image::from_rgb8(slint::SharedPixelBuffer::clone_from_slice(
                                pixels.as_raw(),
                                pixels.width(),
                                pixels.height(),
                            ));
                        model.set_row_data(index, row);
                    }
                }
                Update::LooperCover(..) => {}
                Update::OutputDevices(devices) => {
                    *output_devices.borrow_mut() = devices.clone();
                    let mut names = output_names.borrow_mut();
                    names.clear();
                    names.push(String::new());
                    for device in devices {
                        names.push(device.name);
                    }
                    if let Some(window) = audio_weak.upgrade() {
                        show_output_selection(
                            &window,
                            &output_choices,
                            &output_devices.borrow(),
                            &active_output.borrow(),
                        );
                    }
                }
                Update::OutputApplied(selection, message) => {
                    *active_output.borrow_mut() = selection.clone();
                    if let Some(window) = audio_weak.upgrade() {
                        show_output_selection(
                            &window,
                            &output_choices,
                            &output_devices.borrow(),
                            &selection,
                        );
                        window.set_audio_message(message.into());
                    }
                }
                Update::OutputRejected(error) => {
                    if let Some(window) = audio_weak.upgrade() {
                        show_output_selection(
                            &window,
                            &output_choices,
                            &output_devices.borrow(),
                            &active_output.borrow(),
                        );
                        window.set_audio_message(error.as_str().into());
                    }
                    app.set_message(error.into());
                }
                Update::MidiNavigation(direction) => {
                    if app.get_library_open() && !app.get_tablist_open() {
                        app.invoke_navigate_library(direction);
                    }
                }
                Update::MidiInputs(inputs) => {
                    let mut ids = midi_ids.borrow_mut();
                    ids.clear();
                    let labels = inputs
                        .into_iter()
                        .map(|input| {
                            ids.push(input.id);
                            SharedString::from(input.name)
                        })
                        .collect::<Vec<_>>();
                    let model = ModelRc::new(VecModel::from(labels));
                    app.set_midi_inputs(model.clone());
                    if let Some(window) = midi_weak.upgrade() {
                        window.set_inputs(model);
                    }
                }
                Update::MidiOutputs(outputs, selected, connected) => {
                    let (ids, mut labels, index) =
                        midi_output_choices(outputs, selected.as_deref());
                    if index > 0 && !connected {
                        let label = &mut labels[index as usize];
                        *label = format!("{label} · desconectada").into();
                    }
                    *midi_output_ids.borrow_mut() = ids;
                    if let Some(window) = midi_weak.upgrade() {
                        output_choices.midi.set_vec(labels);
                        window.set_output_index(index);
                        window.invoke_sync_midi_label();
                        if selected.is_some() && !connected {
                            window.set_midi_message("Salida MIDI recordada, pero no conectada. Actualiza los dispositivos para reintentar.".into());
                        }
                    }
                }
                Update::MidiBindings(bindings) => {
                    if let Some(window) = midi_weak.upgrade() {
                        let rows = midi::ACTION_LABELS
                            .iter()
                            .zip(bindings)
                            .map(
                                |(name, [(first, first_reversed), (second, second_reversed)])| {
                                    MidiRow {
                                        name: (*name).into(),
                                        first: first.into(),
                                        second: second.into(),
                                        first_reversed,
                                        second_reversed,
                                    }
                                },
                            )
                            .collect::<Vec<_>>();
                        window.set_bindings(ModelRc::new(VecModel::from(rows)));
                    }
                }
                Update::MidiActivity(index) => {
                    if let Some(window) = midi_weak.upgrade() {
                        window.invoke_show_activity(index as i32);
                    }
                }
                Update::MidiConnected(name) => {
                    if let Some(window) = midi_weak.upgrade() {
                        window.set_connected_input(name.into());
                        window.set_last_received("".into());
                    }
                }
                Update::MidiReceived(message) => {
                    if let Some(window) = midi_weak.upgrade() {
                        window.set_last_received(message.into());
                    }
                }
                Update::MidiInputActivity => {
                    activity.set(Instant::now());
                    app.set_idle_cover_visible(false);
                }
                Update::MidiLearning(learning) => {
                    if let Some(window) = midi_weak.upgrade() {
                        window.set_learning(learning.map_or(-1, |(index, _)| index as i32));
                        window.set_learning_slot(learning.map_or(-1, |(_, slot)| slot as i32));
                    }
                }
                Update::MidiMessage(message) => {
                    if let Some(window) = midi_weak.upgrade() {
                        window.set_midi_message(message.clone().into());
                    }
                    app.set_midi_message(message.into());
                }
                Update::Loaded(id, title, loaded_generation, bpm) => {
                    playhead = Default::default();
                    latest_status = None;
                    generation = Some(loaded_generation);
                    app.set_cue_editable(false);
                    app.set_cue_ready(false);
                    app.set_cue_markers(ModelRc::default());
                    app.set_current_track(title.into());
                    app.set_track_bpm(
                        bpm.filter(|value| value.is_finite() && *value > 0.0)
                            .unwrap_or(0.0) as f32,
                    );
                    app.set_active_key(id.to_string().into());
                    let model = app.get_tracks();
                    let index = model
                        .as_any()
                        .downcast_ref::<TrackModel>()
                        .and_then(|model| model.position(id));
                    app.set_reveal_index(index.map_or(-1, |index| index as i32));
                    app.set_wave_image(slint::Image::default());
                    app.set_cover_image(slint::Image::default());
                    app.set_message("".into());
                }
                Update::CueState(cue_generation, editable, cues)
                    if generation == Some(cue_generation) =>
                {
                    app.set_cue_editable(editable);
                    app.set_cue_ready(true);
                    app.set_cue_2_set(cues[1].is_some());
                    app.set_cue_3_set(cues[2].is_some());
                    app.set_cue_4_set(cues[3].is_some());
                    app.set_cue_markers(ModelRc::new(VecModel::from(
                        cues.into_iter()
                            .enumerate()
                            .filter_map(|(slot, ms)| {
                                ms.map(|ms| CueMarker {
                                    slot: (slot + 1) as i32,
                                    position_ms: ms as f32,
                                })
                            })
                            .collect::<Vec<_>>(),
                    )));
                }
                Update::CueState(..) => {}
                Update::Waveform(loaded_generation, wave)
                    if generation == Some(loaded_generation) =>
                {
                    if wave.is_some() {
                        perf_mark("wave-published");
                    }
                    app.set_wave_image(wave.map(slint::Image::from_rgba8).unwrap_or_default());
                }
                Update::TrackCover(loaded_generation, pixels)
                    if generation == Some(loaded_generation) =>
                {
                    app.set_cover_image(slint::Image::from_rgb8(pixels));
                    perf_mark("cover-published");
                }
                Update::Waveform(..) | Update::TrackCover(..) => {}
                Update::Status(status) => latest_status = Some(status),
                Update::ResetPlayhead => {
                    playhead = Default::default();
                    latest_status = None;
                }
                Update::Message(message) => {
                    if let Some(window) = audio_weak.upgrade() {
                        window.set_audio_message(message.clone().into());
                    }
                    app.set_message(message.into());
                }
                Update::ImportCancelable(enabled) => {
                    app.set_import_cancelable(enabled);
                    if enabled {
                        app.set_importing(true);
                    }
                    if let Some(window) = import_weak.upgrade() {
                        window.set_can_cancel(enabled);
                        if enabled {
                            import_report_open = true;
                            import_cancelled = false;
                            import_log.set_vec(Vec::new());
                            window.set_status("Preparando importación…".into());
                            window.set_item("".into());
                            window.set_current(0);
                            window.set_total(0);
                            window.set_failed(false);
                            show_settings(&app, &window);
                        }
                    }
                }
                Update::ImportActivity(stage, item, current, total) => {
                    if let Some(window) = import_weak.upgrade() {
                        if window.get_can_cancel() {
                            window.set_status(stage.into());
                            window.set_item(item.into());
                            window.set_current(current.min(i32::MAX as usize) as i32);
                            window.set_total(total.min(i32::MAX as usize) as i32);
                        }
                    }
                }
                Update::ImportEntry(entry) => {
                    if entry.error {
                        if let Some(window) = import_weak.upgrade() {
                            window.set_failed(true);
                        }
                    }
                    import_log.push(entry);
                }
                Update::ImportCancelled => import_cancelled = true,
                Update::ImportFinished(message) => {
                    app.set_importing(false);
                    if import_report_open {
                        import_report_open = false;
                        if let Some(window) = import_weak.upgrade() {
                            if let Some(error) = message.strip_prefix("Error: ") {
                                if error == "import cancelled" {
                                    import_cancelled = true;
                                } else if !(0..import_log.row_count()).any(|index| {
                                    import_log.row_data(index).is_some_and(|entry| {
                                        entry.error && entry.detail.as_str() == error
                                    })
                                }) {
                                    import_log.push(ImportLogRow {
                                        item: "Importación".into(),
                                        detail: error.into(),
                                        error: true,
                                    });
                                    window.set_failed(true);
                                }
                            }
                            let status = if import_cancelled {
                                "Importación cancelada"
                            } else if window.get_failed() {
                                "Importación terminada con errores"
                            } else {
                                "Importación completada"
                            };
                            window.set_status(status.into());
                            window.set_item(if import_cancelled {
                                "Se conservaron las pistas ya añadidas.".into()
                            } else {
                                "".into()
                            });
                            window.set_total(0);
                            if app.get_tablist_open() {
                                app.set_tablist_message(status.into());
                            }
                            app.set_message(status.into());
                        }
                        continue;
                    }
                    if !message.is_empty() {
                        if app.get_tablist_open() {
                            app.set_tablist_message(message.as_str().into());
                        }
                        app.set_message(message.into());
                    }
                }
                Update::TablistSources(sources) => {
                    tablist_source_paths = sources;
                    let model = app.get_tablist_rows();
                    let mut rows: Vec<_> = (0..model.row_count())
                        .filter_map(|index| model.row_data(index))
                        .collect();
                    mark_downloaded(&mut rows, &tablist_source_paths);
                    app.set_tablist_rows(ModelRc::new(VecModel::from(rows)));
                }
                Update::TablistResults(query, offset, total, mut rows) => {
                    mark_downloaded(&mut rows, &tablist_source_paths);
                    app.set_tablist_searching(false);
                    app.set_tablist_query(query.into());
                    app.set_tablist_offset(offset as i32);
                    app.set_tablist_total(total.min(i32::MAX as usize) as i32);
                    app.set_tablist_message(if rows.is_empty() {
                        "Sin resultados".into()
                    } else {
                        format!(
                            "{}–{} de aproximadamente {total}",
                            offset + 1,
                            offset + rows.len()
                        )
                        .into()
                    });
                    app.set_tablist_rows(ModelRc::new(VecModel::from(rows)));
                }
                Update::TablistSearchError(error) => {
                    app.set_tablist_searching(false);
                    app.set_tablist_message(error.into());
                }
                Update::BpmSuggestion(root, id, result) => {
                    if bpm_target.borrow().as_ref() == Some(&(root, id)) {
                        if let Some(window) = bpm_weak.upgrade() {
                            window.set_analyzing(false);
                            match result {
                                Ok(Some(bpm)) => {
                                    window.set_bpm(format!("{bpm:.1}").into());
                                    window.set_message(
                                        "Sugerencia calculada; revísala antes de guardar.".into(),
                                    );
                                }
                                Ok(None) => window.set_message(
                                    "No se pudo estimar el BPM; introdúcelo manualmente.".into(),
                                ),
                                Err(error) => window.set_message(format!("Error: {error}").into()),
                            }
                        }
                    }
                }
                Update::BpmSaved(root, id, bpm) => {
                    if bpm_target.borrow().as_ref() == Some(&(root, id)) {
                        if let Some(window) = bpm_weak.upgrade() {
                            window.set_message("BPM guardado.".into());
                        }
                    }
                    if app.get_active_key().as_str() == id.to_string() {
                        app.set_track_bpm(bpm as f32);
                    }
                }
                Update::ActiveBpm(id, bpm) => {
                    if app.get_active_key().as_str() == id.to_string() {
                        app.set_track_bpm(bpm.unwrap_or_default() as f32);
                    }
                }
                Update::BpmBatchStarted(total) => {
                    app.set_importing(true);
                    batch_missing.borrow_mut().clear();
                    if let Some(window) = batch_weak.upgrade() {
                        update_missing_rows(&window, &[]);
                        window.set_status(format!("Reanalizando · 0/{total}").into());
                        window.set_detail("".into());
                        window.set_progress(0.0);
                        window.set_running(true);
                        show_settings(&app, &window);
                    }
                }
                Update::BpmBatchProgress(progress, missing) => {
                    let summary = bpm_batch::summarize(&progress);
                    if let Some(window) = batch_weak.upgrade() {
                        window.set_status(summary.as_str().into());
                        window.set_progress(
                            progress.report.processed as f32 / progress.report.total.max(1) as f32,
                        );
                        window.set_running(!progress.done());
                        if progress.done() {
                            let detail = progress
                                .error
                                .clone()
                                .or_else(|| progress.report.errors.first().cloned())
                                .unwrap_or_default();
                            window.set_detail(detail.into());
                            update_missing_rows(&window, &missing);
                        }
                    }
                    if progress.done() {
                        *batch_missing.borrow_mut() = missing;
                        app.set_importing(false);
                        app.set_message(summary.into());
                    }
                }
                Update::RandomStatus(enabled, remaining) => {
                    app.set_random_enabled(enabled);
                    app.set_random_remaining(remaining.into());
                }
                Update::RoundGuide(bars) => {
                    app.set_round_guide_bars(bars as i32);
                    if bars > 0 {
                        app.set_round_guide_input(bars.to_string().into());
                        if bars != round_interval {
                            match round_preferences.as_ref().map_or(Ok(()), |path| {
                                settings::write(path, &serde_json::json!(bars))
                            }) {
                                Ok(()) => round_interval = bars,
                                Err(error) => {
                                    app.set_message(
                                        format!(
                                            "No se pudo guardar el intervalo de rondas: {error}"
                                        )
                                        .into(),
                                    );
                                }
                            }
                        }
                    }
                }
                Update::Error(error) => {
                    let message = format!("Error: {error}");
                    if missing_target.borrow().is_some() {
                        if let Some(window) = missing_weak.upgrade() {
                            if !window.get_restoring() {
                                window.set_status(message.as_str().into());
                            }
                        }
                    }
                    if let Some(window) = bpm_weak.upgrade() {
                        window.set_analyzing(false);
                        window.set_message(message.clone().into());
                    }
                    if let Some(window) = audio_weak
                        .upgrade()
                        .filter(|w| w.window().is_visible() && w.get_tab() == 1)
                    {
                        window.set_audio_message(message.clone().into());
                    }
                    app.set_message(message.into());
                }
            }
        }
        if let Some(status) = &latest_status {
            if let Some(window) = audio_weak.upgrade() {
                window.set_left_level(status.output_left_level_pct);
                window.set_right_level(status.output_right_level_pct);
                let output_config = (
                    status.output_error.is_some(),
                    status.output_sample_rate,
                    status.output_buffer_frames,
                );
                if shown_output_config != Some(output_config) {
                    shown_output_config = Some(output_config);
                    let config = match output_config {
                        (true, _, _) => "Salida de audio no disponible.".to_string(),
                        (false, Some(rate), Some(frames)) => {
                            format!("En uso: {rate} Hz · Búfer: {frames} frames solicitados")
                        }
                        (false, Some(rate), None) => {
                            format!("En uso: {rate} Hz · Búfer: sistema (tamaño desconocido)")
                        }
                        (false, None, _) => "Salida de audio aún no iniciada.".to_string(),
                    };
                    window.set_current_config(config.into());
                }
            }
            app.set_loaded(status.loaded && !status.loading);
            app.set_playing(status.playing);
            app.set_loop_enabled(status.loop_enabled);
            app.set_pitch_lock(status.pitch_lock);
            app.set_speed(status.speed_pct);
            app.set_volume(status.volume_pct);
            app.set_loop_start(if status.total_frames > 0 {
                1000.0 * status.loop_start_frame as f32 / status.total_frames as f32
            } else {
                0.0
            });
            app.set_loop_end(if status.total_frames > 0 {
                1000.0 * status.loop_end_frame as f32 / status.total_frames as f32
            } else {
                1000.0
            });
            let clock = (status.position_ms / 1000, status.duration_ms / 1000);
            let duration = status.duration_ms as f32;
            if app.get_track_duration_ms() != duration {
                app.set_track_duration_ms(duration);
            }
            if shown_clock != Some(clock) {
                shown_clock = Some(clock);
                app.set_clock(
                    format!(
                        "{} / {}",
                        time(status.position_ms),
                        time(status.duration_ms)
                    )
                    .into(),
                );
                app.set_remaining_clock(
                    remaining_track_time(status.position_ms, status.duration_ms).into(),
                );
            }
            let error = status.load_error.as_ref().or(status.output_error.as_ref());
            if shown_error.as_ref() != error {
                shown_error = error.cloned();
                if let Some(error) = error {
                    app.set_message(error.as_str().into());
                }
            }
        }
        let position = playhead.update(now, latest_status);
        if app.get_position() != position {
            app.set_position(position);
        }
        if let Some(timer) = timer_weak.upgrade() {
            if app.get_playing() {
                if !timer.running() {
                    let weak = animation_weak.clone();
                    timer.start(TimerMode::Repeated, FRAME_INTERVAL, move || {
                        if let Some(app) = weak.upgrade() {
                            app.invoke_updates_ready();
                        }
                    });
                }
            } else {
                timer.stop();
            }
        }
        if batch_full {
            wake.request();
        }
    };
    app.on_updates_ready(move || refresh());
    Ok(AppSession {
        _practice: practice,
        _practice_stats: practice_window,
        _audio_wake: audio_wake,
        _timer: timer,
        _preferences: preferences_window,
        _bpm: bpm_window,
        _import: import_window,
        _missing: missing_window,
        _batch: batch_window,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn midi_output_choice_tracks_id_across_refresh_and_absence() {
        use olooper_core::midi::MidiOutputInfo;
        let output = |id: &str| MidiOutputInfo {
            id: id.into(),
            name: id.into(),
        };
        let (ids, _, index) = super::midi_output_choices(
            vec![output("other"), output("controller")],
            Some("controller"),
        );
        assert_eq!(index, 2);
        assert_eq!(ids[(index - 1) as usize], "controller");
        let (ids, labels, index) =
            super::midi_output_choices(vec![output("other")], Some("controller"));
        assert_eq!(ids[(index - 1) as usize], "controller");
        assert!(labels[index as usize].contains("no disponible"));
        assert_eq!(
            super::midi_output_choices(vec![output("controller")], None).2,
            0
        );
    }

    #[test]
    fn remaining_track_clock_is_bounded_and_uses_track_seconds() {
        assert_eq!(super::remaining_track_time(1_200, 61_999), "1:00");
        assert_eq!(super::remaining_track_time(61_999, 61_999), "0:00");
        assert_eq!(super::remaining_track_time(90_000, 61_999), "0:00");
        assert_eq!(super::remaining_track_time(0, 960_000), "16:00");
    }
    #[test]
    fn dropped_loopers_accept_only_container_extensions() {
        use std::path::Path;
        assert!(super::is_dropped_looper(Path::new("loop.SWF")));
        assert!(super::is_dropped_looper(Path::new("loop.ExE")));
        assert!(!super::is_dropped_looper(Path::new("loop.wav")));
        assert!(!super::is_dropped_looper(Path::new("loop.swf.txt")));
    }

    #[test]
    fn startup_library_reopens_only_existing_catalogs() {
        let temp = tempfile::tempdir().unwrap();
        let preferences = temp.path().join("preferences");
        let portable = temp.path().join("Library");
        let remembered = temp.path().join("Mi biblioteca");
        assert_eq!(settings::last_library(&preferences).unwrap(), None);
        assert_eq!(startup_library(None, Some(portable.clone())), None);
        assert!(!portable.exists());

        drop(Library::open(&portable).unwrap());
        drop(Library::open(&remembered).unwrap());
        settings::remember_library(&preferences, &remembered).unwrap();
        let saved = settings::last_library(&preferences).unwrap();
        assert_eq!(
            startup_library(saved.clone(), Some(portable.clone())),
            Some(remembered.clone())
        );
        std::fs::remove_file(remembered.join("olooper.db")).unwrap();
        assert_eq!(startup_library(saved.clone(), None), None);
        assert_eq!(
            startup_library(saved, Some(portable.clone())),
            Some(portable)
        );
        assert!(!remembered.join("olooper.db").exists());
    }

    #[test]
    fn worker_rejects_dropped_loopers_without_their_target_library() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("actual");
        drop(Library::open(&root).unwrap());
        let (commands, rx) = mpsc::channel();
        let (tx, updates) = UpdateSender::channel(None);
        let handle =
            std::thread::spawn(move || worker(rx, tx, player::spawn(), Default::default(), None));
        let other = temp.path().join("otra");
        let drop_files = || Command::ImportDropped(other.clone(), vec![other.join("loop.swf")]);
        commands.send(drop_files()).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Error(error) if error.contains("primero")),
        );
        commands.send(Command::Open(root)).unwrap();
        wait_for(&updates, |u| matches!(u, Update::Library(..)));
        commands.send(drop_files()).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Error(error) if error.contains("cambió")),
        );
        drop(commands);
        handle.join().unwrap();
        assert!(!other.exists());
    }
    #[test]
    fn empty_waveform_does_not_panic() {
        let pixels = super::waveform_pixels(&[]);
        assert_eq!(pixels.width(), 0);
        assert!(pixels.as_slice().is_empty());
    }

    #[test]
    fn mirrored_waveform_preserves_color_and_alpha() {
        let peaks = [0.0, 0.01, 0.2, 0.527, 1.0];
        let pixels = waveform_pixels(&peaks);
        let half = WAVEFORM_HEIGHT as f32 / 2.0;
        for (y, row) in pixels.as_slice().chunks_exact(peaks.len()).enumerate() {
            let distance = (y as f32 + 0.5 - half).abs();
            let shade = distance / half;
            for (pixel, peak) in row.iter().zip(peaks) {
                assert_eq!(
                    (pixel.r, pixel.g, pixel.b, pixel.a),
                    (
                        (40.0 + 78.0 * shade) as u8,
                        (100.0 + 101.0 * shade) as u8,
                        (165.0 + 90.0 * shade) as u8,
                        ((peak * (half - 2.0) - distance + 0.5).clamp(0.0, 1.0) * 255.0) as u8,
                    )
                );
            }
        }
    }

    #[test]
    fn track_cover_matches_reference_jpeg_decode_and_respects_limits() {
        fn jpeg(pixels: &[u8], width: u32, color: image::ExtendedColorType) -> Vec<u8> {
            let mut bytes = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut bytes)
                .encode(pixels, width, 1, color)
                .unwrap();
            bytes
        }

        for bytes in [
            jpeg(
                &[12, 34, 56, 240, 180, 90],
                2,
                image::ExtendedColorType::Rgb8,
            ),
            jpeg(&[12, 240], 2, image::ExtendedColorType::L8),
        ] {
            let reference = cover_reader(bytes.clone()).decode().unwrap().into_rgb8();
            let cover = decode_track_cover(bytes).unwrap();
            assert_eq!((cover.width(), cover.height()), reference.dimensions());
            assert_eq!(cover.as_bytes(), reference.as_raw());
        }
        assert!(
            decode_track_cover(jpeg(&[0; 1025], 1025, image::ExtendedColorType::L8,)).is_none()
        );
        assert!(decode_track_cover(b"invalid jpeg".to_vec()).is_none());
    }
    use super::*;
    use slint::platform::{
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
        Platform, PointerEventButton, WindowAdapter, WindowEvent,
    };
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::Instant;

    #[test]
    fn tap_tempo_averages_beats_and_resets_after_a_pause() {
        let start = Instant::now();
        let mut taps = Vec::new();
        assert_eq!(tap_tempo(&mut taps, start), None);
        assert_eq!(
            tap_tempo(&mut taps, start + Duration::from_millis(500)),
            Some(120.0)
        );
        assert_eq!(
            tap_tempo(&mut taps, start + Duration::from_millis(1000)),
            Some(120.0)
        );
        assert_eq!(tap_tempo(&mut taps, start + Duration::from_secs(5)), None);
        assert_eq!(taps.len(), 1);
        assert_eq!(
            tap_tempo(&mut taps, start + Duration::from_millis(5050)),
            None
        );
    }

    #[test]
    fn navigation_wraps_and_tablist_requires_all_tracks() {
        assert_eq!(adjacent_track_index(Some(0), 3, -1), 2);
        assert_eq!(adjacent_track_index(Some(2), 3, 1), 0);
        assert_eq!(adjacent_track_index(None, 1, -1), 0);
        let mut rows = vec![TablistRow {
            path: "looper/test".into(),
            loops: "2".into(),
            ..Default::default()
        }];
        let source = "https://tablist.net/looper/test".to_string();
        mark_downloaded(&mut rows, std::slice::from_ref(&source));
        assert!(!rows[0].downloaded);
        mark_downloaded(&mut rows, &[source.clone(), source]);
        assert!(rows[0].downloaded);
    }

    #[test]
    fn background_panic_reports_error_and_releases_import_context() {
        let id = "slint-test-background-panic";
        let result = guard_background("La importación", || {
            import_jobs::with_import_context(id, || panic!("simulated failure"))
        });
        assert!(result.unwrap_err().contains("puedes intentarlo de nuevo"));
        assert!(import_jobs::with_import_context(id, || ()).is_ok());
        assert_eq!(guard_background("Prueba", || 42).unwrap(), 42);
    }

    #[test]
    fn polling_backs_off_only_when_transport_is_idle() {
        assert_eq!(poll_interval(false, false), IDLE_INTERVAL);
        assert_eq!(poll_interval(true, false), FRAME_INTERVAL);
        assert_eq!(poll_interval(false, true), JOB_INTERVAL);
        assert_eq!(poll_interval(true, true), FRAME_INTERVAL);
    }

    #[test]
    fn idle_worker_publishes_changes_without_repeating_the_snapshot() {
        let (commands, rx) = mpsc::channel();
        let (tx, updates) = UpdateSender::channel(None);
        let worker =
            std::thread::spawn(move || worker(rx, tx, player::spawn(), Default::default(), None));
        wait_for(&updates, |update| matches!(update, Update::Status(_)));
        assert!(matches!(
            updates.recv_timeout(IDLE_INTERVAL + JOB_INTERVAL),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        commands.send(Command::Volume(37.0)).unwrap();
        wait_for(
            &updates,
            |update| matches!(update, Update::Status(status) if status.volume_pct == 37.0),
        );
        drop(commands);
        worker.join().unwrap();
    }

    #[test]
    fn output_selection_checks_fields_and_keeps_device_defaults() {
        let names = vec![String::new(), "Interfaz".into()];
        let selected = output_selection(&names, 1, "3", "48000", "256").unwrap();
        assert_eq!(selected.device_name.as_deref(), Some("Interfaz"));
        assert_eq!(selected.first_channel, 2);
        assert_eq!(selected.sample_rate, Some(48_000));
        assert_eq!(selected.buffer_frames, Some(256));
        assert_eq!(
            parse_output_preferences(&output_preferences(&selected)),
            Some(selected)
        );
        assert!(parse_output_preferences(&serde_json::json!({"first_channel": 1})).is_none());
        assert_eq!(
            output_selection(&names, 0, "1", "", "").unwrap(),
            player::OutputSelection::default()
        );
        assert!(output_selection(&names, 1, "2", "", "").is_err());
        assert!(output_selection(&names, 1, "1", "-1", "").is_err());
        assert_eq!(
            output_selection(&names, 0, "1", "0", "0").unwrap(),
            player::OutputSelection::default()
        );
        assert_eq!(
            output_selection(&names, 0, "1", "Sistema", "Sistema").unwrap(),
            player::OutputSelection::default()
        );
        assert!(output_selection(&names, -1, "1", "", "").is_err());
    }

    #[test]
    fn audio_options_only_show_supported_pairs_rates_and_buffers() {
        let devices = vec![player::AudioOutputDevice {
            id: "x".into(),
            name: "x".into(),
            channels: 6,
            sample_rates: vec![44_100, 48_000],
            buffer_size_min: Some(128),
            buffer_size_max: Some(512),
            is_default: true,
        }];
        assert_eq!(
            audio_capabilities(&devices, 0),
            (
                vec!["1", "3", "5"].into_iter().map(String::from).collect(),
                vec!["Sistema", "44100", "48000"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                vec!["Sistema", "128", "256", "512"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            )
        );
        assert!(audio_capabilities(&devices, 2).0.is_empty());
    }

    #[test]
    fn random_uses_nearest_loop_ending_like_original() {
        let mut status = olooper_core::player_status::PlayerStatus::empty();
        status.loaded = true;
        status.playing = true;
        status.loop_end_ms = 59_000;
        let desired = Duration::from_secs(120);
        assert_eq!(
            nearest_loop_end(&status, desired).unwrap().0,
            Duration::from_secs(118)
        );
        status.loop_end_ms = 41_000;
        assert_eq!(
            nearest_loop_end(&status, desired).unwrap().0,
            Duration::from_secs(123)
        );
        status.loop_end_ms = 80_000;
        assert_eq!(
            nearest_loop_end(&status, desired).unwrap().0,
            Duration::from_secs(80)
        );
        status.loop_end_ms = 40_000;
        status.position_ms = 10_000;
        status.loop_enabled = false;
        assert_eq!(
            nearest_loop_end(&status, desired).unwrap().0,
            Duration::from_secs(30)
        );
        status.loop_enabled = true;
        status.position_ms = 0;
        status.speed_pct = 200.0;
        assert_eq!(
            nearest_loop_end(&status, desired).unwrap().0,
            Duration::from_secs(120)
        );
        status.pitch_lock = true;
        assert_eq!(
            nearest_loop_end(&status, desired).unwrap().0,
            Duration::from_secs(120)
        );
        status.playing = false;
        assert_eq!(random_timing(&status, desired, false), (120, false));
    }

    #[test]
    fn random_countdown_shows_the_scheduled_boundary_and_keeps_counting_after_preload() {
        let mut status = olooper_core::player_status::PlayerStatus::empty();
        let two_minutes = Duration::from_secs(120);
        assert_eq!(random_timing(&status, two_minutes, false), (120, false));
        status.loaded = true;
        status.playing = true;
        status.loop_end_ms = 59_000;
        assert_eq!(random_timing(&status, two_minutes, false), (118, false));
        status.loop_end_ms = 41_000;
        assert_eq!(random_timing(&status, two_minutes, false), (123, false));
        status.position_ms = 39_500;
        status.playing = false;
        assert_eq!(random_timing(&status, Duration::ZERO, false), (2, false));
        status.playing = true;
        status.position_ms = 40_500;
        let nominal = Duration::from_secs(3);
        assert_eq!(random_timing(&status, nominal, false), (1, true));
        status.position_ms = 40_950;
        assert_eq!(random_timing(&status, nominal, true), (1, false));
        // If decoding misses an endpoint, the engine waits for the next one.
        status.position_ms = 1_000;
        assert_eq!(random_timing(&status, nominal, true), (40, false));
    }

    #[test]
    #[ignore = "requires network and OLOOPER_TABLIST_TEST_HELPER"]
    fn tablist_import_works_while_library_is_open_in_this_process() {
        let dir = tempfile::tempdir().unwrap();
        let owner = Library::open(dir.path()).unwrap();
        let (tx, _) = UpdateSender::channel(None);
        let summary = import_tablist(
            dir.path(),
            "https://tablist.net/looper/l-hundo-skratch-sesh-beats-3",
            &tx,
            "slint-network-test",
        )
        .unwrap();
        assert!(!summary.contains(" — "), "{summary}");
        assert!(!owner.list_tracks().unwrap().is_empty(), "{summary}");
    }

    #[test]
    fn settings_windows_draw_their_content() {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                let windows = Rc::new(RefCell::new(Vec::new()));
                struct SharedPlatform(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);
                impl Platform for SharedPlatform {
                    fn create_window_adapter(
                        &self,
                    ) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
                        self.0.borrow_mut().push(window.clone());
                        Ok(window)
                    }
                }
                assert!(
                    slint::platform::set_platform(Box::new(SharedPlatform(windows.clone())))
                        .is_ok()
                );
                let preferences = PreferencesWindow::new().unwrap();
                preferences.set_bindings(ModelRc::new(VecModel::from(vec![MidiRow {
                    name: "Reproducir / pausar".into(),
                    first: "Canal 1 · Note 60".into(),
                    second: "Canal 16 · CC 127".into(),
                    ..Default::default()
                }])));
                let bpm = BpmWindow::new().unwrap();
                let batch = BpmBatchWindow::new().unwrap();
                batch.set_status("Finalizado · 1 audio ausente".into());
                batch.set_missing(ModelRc::new(VecModel::from(vec![SharedString::from(
                    "Audio · Biblioteca/Looper/Loop.wav",
                )])));
                let report = ImportWindow::new().unwrap();
                report.set_status("Importación terminada con errores".into());
                report.set_entries(ModelRc::new(VecModel::from(vec![ImportLogRow {
                    item: "dañado.swf".into(),
                    detail: "No se pudo leer el contenedor.".into(),
                    error: true,
                }])));
                let missing = MissingAudioWindow::new().unwrap();
                missing.set_track_title("Loop sin archivo".into());
                missing.set_expected_path("Biblioteca/Looper/Loop.wav".into());
                preferences.show().unwrap();
                bpm.show().unwrap();
                batch.show().unwrap();
                report.show().unwrap();
                missing.show().unwrap();
                assert_eq!(windows.borrow().len(), 5);
                for (window, (name, width, height)) in windows.borrow().iter().zip([
                    ("Preferencias", 800, 600),
                    ("BPM", 440, 270),
                    ("Reanálisis de BPM", 680, 430),
                    ("Importación", 650, 460),
                    ("Audio no encontrado", 600, 300),
                ]) {
                    window.set_size(slint::PhysicalSize::new(width, height));
                    let mut pixels =
                        slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(width, height);
                    assert!(window.draw_if_needed(|renderer| {
                        renderer.render(pixels.make_mut_slice(), width as usize);
                    }));
                    let heading = &pixels.as_slice()[10 * width as usize..60 * width as usize];
                    assert!(
                        heading.iter().filter(|pixel| pixel.r > 150).count() > 25,
                        "{name}: no se dibujó la cabecera"
                    );
                }
                let app = AppWindow::new().unwrap();
                let transitions = Rc::new(RefCell::new(Vec::new()));
                let changes = transitions.clone();
                preferences.on_tab_changed(move |tab| changes.borrow_mut().push(tab));
                preferences.set_idle_seconds("123".into());
                preferences.set_renderer_option_available(true);
                preferences.set_low_memory_renderer(true);
                for tab in [1, 2, 3, 0] {
                    open_preferences(&app, &preferences, tab);
                    open_preferences(&app, &preferences, tab);
                    let window = windows.borrow()[0].clone();
                    window.set_size(slint::PhysicalSize::new(680, 520));
                    window.request_redraw();
                    let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(680, 520);
                    assert!(window.draw_if_needed(|renderer| {
                        renderer.render(pixels.make_mut_slice(), 680);
                    }));
                    let content = &pixels.as_slice()[90 * 680..180 * 680];
                    assert!(
                        content.iter().any(|pixel| pixel.r > 150),
                        "pestaña {tab} vacía"
                    );
                }
                assert_eq!(*transitions.borrow(), [1, 2, 3, 0]);
                assert_eq!(preferences.get_idle_seconds().as_str(), "123");
                assert!(preferences.get_low_memory_renderer());
                preferences.hide().unwrap();
                app.set_cover_idle_seconds(42);
                open_preferences(&app, &preferences, 2);
                assert_eq!(preferences.get_idle_seconds().as_str(), "42");
                assert!(!preferences.get_low_memory_renderer());

                let choices = OutputChoices::attach(&preferences);
                slint::platform::update_timers_and_animations();
                let device = player::AudioOutputDevice {
                    id: "test".into(),
                    name: "Interfaz de prueba".into(),
                    channels: 4,
                    sample_rates: vec![44_100, 48_000],
                    buffer_size_min: Some(128),
                    buffer_size_max: Some(512),
                    is_default: true,
                };
                let selected = player::OutputSelection {
                    device_name: Some(device.name.clone()),
                    first_channel: 2,
                    sample_rate: Some(48_000),
                    buffer_frames: Some(256),
                };
                for label in ["Controlador", "Controlador actualizado"] {
                    show_output_selection(
                        &preferences,
                        &choices,
                        std::slice::from_ref(&device),
                        &selected,
                    );
                    choices
                        .midi
                        .set_vec(vec!["Sin salida".into(), label.into()]);
                    preferences.set_output_index(1);
                    preferences.invoke_sync_midi_label();
                    slint::platform::update_timers_and_animations();
                    assert_eq!(preferences.get_device_index(), 1);
                    assert_eq!(preferences.get_pair_index(), 1);
                    assert_eq!(preferences.get_rate_index(), 2);
                    assert_eq!(preferences.get_buffer_index(), 2);
                    assert_eq!(preferences.get_output_index(), 1);
                }
                show_output_selection(&preferences, &choices, &[], &selected);
                slint::platform::update_timers_and_animations();
                assert_eq!(preferences.get_device_index(), 1);
                assert_eq!(preferences.get_pair_index(), -1);
                assert_eq!(
                    choices.devices.row_data(1).unwrap().as_str(),
                    "Interfaz de prueba (no disponible)"
                );
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn library_draws_track_titles_and_dispatches_the_play_icon() {
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(|| {
                struct TestPlatform(Rc<MinimalSoftwareWindow>);
                impl Platform for TestPlatform {
                    fn create_window_adapter(
                        &self,
                    ) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                        Ok(self.0.clone())
                    }
                }

                let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
                assert!(
                    slint::platform::set_platform(Box::new(TestPlatform(window.clone()))).is_ok()
                );
                let app = AppWindow::new().unwrap();
                let weak = app.as_weak();
                app.global::<MainFocus>().on_restore(move || {
                    if let Some(app) = weak.upgrade() {
                        app.invoke_focus_shortcuts();
                    }
                });
                app.set_library_open(true);
                app.set_loaded(true);
                app.set_playing(true);
                app.set_active_key("42".into());
                app.set_track_count(1);
                app.show().unwrap();
                let size = slint::PhysicalSize::new(880, 560);
                window.set_size(size);

                let render_track = |title: &str, bpm: &str| {
                    let tracks = [Track {
                        id: 42,
                        title: title.into(),
                        bpm: bpm.parse().ok(),
                        ..catalog_sample()
                    }];
                    let mut filter = CatalogFilter::new(&tracks);
                    app.set_tracks(ModelRc::new(TrackModel::new(
                        filter.visible_labels(&tracks, &[0]),
                    )));
                    let mut pixels =
                        slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(size.width, size.height);
                    window.request_redraw();
                    assert!(window.draw_if_needed(|renderer| {
                        renderer.render(pixels.make_mut_slice(), size.width as usize);
                    }));
                    pixels
                };
                let render = |title: &str| render_track(title, "120");
                let empty = render("");
                app.set_show_library_bpm(false);
                let hidden_bpm = render("Tema de prueba");
                let hidden_no_bpm_text = render_track("Tema de prueba", "");
                app.set_show_library_bpm(true);
                let no_bpm_text = render_track("Tema de prueba", "");
                let titled = render("Tema de prueba");
                let practice_reset = Rc::new(Cell::new(false));
                let reset = practice_reset.clone();
                app.on_reset_practice(move || reset.set(true));
                app.set_practice_time("88:88".into());
                let changed_time = render("Tema de prueba");
                let changed_text = (0..80).find_map(|y| {
                    (650..866).find_map(|x| {
                        let pixel = y * size.width as usize + x;
                        (changed_time.as_slice()[pixel] != titled.as_slice()[pixel])
                            .then_some(slint::LogicalPosition::new(x as f32, y as f32))
                    })
                });
                let practice_corner =
                    changed_text.expect("El tiempo de práctica no se dibuja arriba a la derecha");
                for event in [
                    slint::platform::WindowEvent::PointerPressed {
                        position: practice_corner,
                        button: slint::platform::PointerEventButton::Left,
                    },
                    slint::platform::WindowEvent::PointerReleased {
                        position: practice_corner,
                        button: slint::platform::PointerEventButton::Left,
                    },
                ] {
                    app.window().dispatch_event(event);
                }
                assert!(
                    practice_reset.get(),
                    "Práctica no responde en la esquina derecha"
                );
                let opened = Rc::new(Cell::new(false));
                let stats = opened.clone();
                app.on_practice_stats(move || stats.set(true));
                let stats_button =
                    slint::LogicalPosition::new((size.width - 30) as f32, practice_corner.y);
                app.window()
                    .dispatch_event(slint::platform::WindowEvent::PointerPressed {
                        position: stats_button,
                        button: slint::platform::PointerEventButton::Left,
                    });
                app.window()
                    .dispatch_event(slint::platform::WindowEvent::PointerReleased {
                        position: stats_button,
                        button: slint::platform::PointerEventButton::Left,
                    });
                assert!(opened.get(), "El botón de estadísticas no responde");
                app.set_practice_time("00:00".into());
                app.set_track_duration_ms(1000.0);
                app.set_cue_markers(ModelRc::new(VecModel::from(vec![CueMarker {
                    slot: 2,
                    position_ms: 500.0,
                }])));
                let with_cue = render("Tema de prueba");
                let waveform = (65..170)
                    .find_map(|y| {
                        (440..560).find_map(|x| {
                            (with_cue.as_slice()[y * size.width as usize + x]
                                == slint::Rgb8Pixel {
                                    r: 74,
                                    g: 222,
                                    b: 128,
                                })
                            .then_some(slint::LogicalPosition::new(x as f32, y as f32))
                        })
                    })
                    .expect("el CUE guardado no se dibujó sobre la forma de onda");
                let waveform_height = app.get_waveform_height();
                app.set_waveform_height(0);
                let hidden_wave = render("Tema de prueba");
                let marker_color = slint::Rgb8Pixel {
                    r: 74,
                    g: 222,
                    b: 128,
                };
                assert!(
                    !(65..170).any(|y| (440..560).any(|x| hidden_wave.as_slice()
                        [y * size.width as usize + x]
                        == marker_color)),
                    "el CUE se dibujó con la onda oculta"
                );
                app.set_waveform_height(waveform_height);
                app.set_cue_markers(ModelRc::default());
                assert!(
                    empty.as_bytes() != titled.as_bytes(),
                    "el título no se dibujó"
                );
                assert!(
                    (200..255).any(|y| (20..48).any(|x| titled.as_slice()
                        [y * size.width as usize + x]
                        == slint::Rgb8Pixel {
                            r: 74,
                            g: 163,
                            b: 255
                        })),
                    "el símbolo de reproducción no se dibujó"
                );
                let clicked = Rc::new(RefCell::new(None));
                let result = clicked.clone();
                app.on_select_track(move |key| *result.borrow_mut() = Some(key));
                let adjusted_bpm = Rc::new(RefCell::new(None));
                let adjusted = adjusted_bpm.clone();
                app.on_adjust_track_bpm(move |key| *adjusted.borrow_mut() = Some(key));
                let width = size.width as usize;
                let icon_background = slint::Rgb8Pixel {
                    r: 25,
                    g: 46,
                    b: 67,
                };
                let row_icon = (250..500)
                    .flat_map(|y| (232..272).map(move |x| (x, y)))
                    .find(|&(x, y)| titled.as_slice()[y * width + x] == icon_background)
                    .expect("no aparece el botón de la fila");
                let rows_with_color = |color| {
                    (250..500)
                        .filter(|&y| titled.as_slice()[y * width + row_icon.0 + 5] == color)
                        .collect::<Vec<_>>()
                };
                let row = rows_with_color(slint::Rgb8Pixel {
                    r: 24,
                    g: 57,
                    b: 83,
                });
                let icon = rows_with_color(icon_background);
                let row_height = *row.first().unwrap()..=*row.last().unwrap();
                let center =
                    |rows: &[usize]| (rows.first().unwrap() + rows.last().unwrap()) as f32 / 2.0;
                assert!(
                    (center(&row) - center(&icon)).abs() <= 1.0,
                    "el botón no está centrado en la fila"
                );
                let position = slint::LogicalPosition::new(row_icon.0 as f32, row_icon.1 as f32);
                app.window().dispatch_event(WindowEvent::PointerPressed {
                    position,
                    button: PointerEventButton::Left,
                });
                app.window().dispatch_event(WindowEvent::PointerReleased {
                    position,
                    button: PointerEventButton::Left,
                });
                assert_eq!(
                    clicked.borrow().as_ref().map(SharedString::as_str),
                    Some("42")
                );
                let title = slint::LogicalPosition::new(305.0, center(&row));
                let press_pointer = |position| {
                    app.window().dispatch_event(WindowEvent::PointerPressed {
                        position,
                        button: PointerEventButton::Left,
                    });
                };
                let release_pointer = |position| {
                    app.window().dispatch_event(WindowEvent::PointerReleased {
                        position,
                        button: PointerEventButton::Left,
                    });
                };
                clicked.borrow_mut().take();
                press_pointer(title);
                release_pointer(title);
                assert!(
                    clicked.borrow().is_none(),
                    "un clic en el título no reproduce"
                );
                press_pointer(title);
                release_pointer(title);
                assert_eq!(
                    clicked
                        .borrow_mut()
                        .take()
                        .as_ref()
                        .map(SharedString::as_str),
                    Some("42"),
                    "el doble clic en el título reproduce"
                );
                let bpm_x = (480..860)
                    .find(|&x| {
                        row_height.clone().any(|y| {
                            titled.as_slice()[y * width + x]
                                != no_bpm_text.as_slice()[y * width + x]
                        })
                    })
                    .expect("no aparece el valor de BPM");
                let bpm_cell = slint::LogicalPosition::new(bpm_x as f32, center(&row));
                press_pointer(bpm_cell);
                release_pointer(bpm_cell);
                assert!(adjusted_bpm.borrow().is_none(), "un clic no abre el ajuste");
                press_pointer(bpm_cell);
                release_pointer(bpm_cell);
                assert_eq!(
                    adjusted_bpm
                        .borrow_mut()
                        .take()
                        .as_ref()
                        .map(SharedString::as_str),
                    Some("42"),
                    "el doble clic en BPM abre el ajuste"
                );
                assert!(
                    clicked.borrow().is_none(),
                    "el doble clic en BPM no debe iniciar la reproducción"
                );
                for y in row_height {
                    let range = y * width..(y + 1) * width;
                    assert_eq!(
                        hidden_bpm.as_slice()[range.clone()],
                        hidden_no_bpm_text.as_slice()[range],
                        "el BPM sigue afectando al dibujo de la fila con la columna oculta"
                    );
                }
                app.set_loaded(false);
                let outside = slint::LogicalPosition::new(450.0, 225.0);
                for (destination, expected) in [(outside, None), (waveform, Some("42"))] {
                    press_pointer(title);
                    app.invoke_move_track_drag(destination.x, destination.y);
                    assert!(
                        app.get_track_dragging(),
                        "la fila no inició el arrastre hacia {destination:?}"
                    );
                    assert_eq!(
                        app.get_over_waveform(),
                        expected.is_some(),
                        "el destino no coincide con la forma de onda: {destination:?}"
                    );
                    app.window().dispatch_event(WindowEvent::PointerMoved {
                        position: destination,
                    });
                    assert!(
                        clicked.borrow().is_none(),
                        "arrastrar no reproduce antes de soltar"
                    );
                    release_pointer(destination);
                    app.invoke_finish_track_drag();
                    assert_eq!(
                        clicked
                            .borrow_mut()
                            .take()
                            .as_ref()
                            .map(SharedString::as_str),
                        expected,
                        "solo soltar en la forma de onda reproduce"
                    );
                }
                app.set_loaded(true);
                let paused = Rc::new(std::cell::Cell::new(0));
                let pauses = paused.clone();
                app.on_pause_track(move || pauses.set(pauses.get() + 1));
                let press = |text: &str| {
                    app.window()
                        .dispatch_event(WindowEvent::KeyPressed { text: text.into() });
                    app.window()
                        .dispatch_event(WindowEvent::KeyReleased { text: text.into() });
                };
                press(" ");
                assert_eq!(paused.get(), 1);
                let toggled = Rc::new(Cell::new(0));
                let toggles = toggled.clone();
                app.on_toggle_round_guide(move || toggles.set(toggles.get() + 1));
                press("g");
                assert_eq!(toggled.get(), 1);
                let favorites = Rc::new(Cell::new(0));
                let favorite = favorites.clone();
                app.on_toggle_current_favorite(move || favorite.set(favorite.get() + 1));
                press("f");
                assert_eq!(favorites.get(), 1);
                let typed = Rc::new(RefCell::new(SharedString::default()));
                let query = typed.clone();
                app.on_search_tracks(move |text| *query.borrow_mut() = text);
                let search_y = (row_icon.1.saturating_sub(34)..row_icon.1 + 8)
                    .find(|&y| {
                        [120, 180].into_iter().all(|x| {
                            titled.as_slice()[y * size.width as usize + x]
                                == (slint::Rgb8Pixel {
                                    r: 25,
                                    g: 35,
                                    b: 51,
                                })
                        })
                    })
                    .expect("no se dibujó el campo de búsqueda con la paleta de oLooper");
                let search = slint::LogicalPosition::new(100.0, search_y as f32 + 3.0);
                app.window().dispatch_event(WindowEvent::PointerPressed {
                    position: search,
                    button: PointerEventButton::Left,
                });
                app.window().dispatch_event(WindowEvent::PointerReleased {
                    position: search,
                    button: PointerEventButton::Left,
                });
                press("x");
                press(" ");
                press("g");
                press("f");
                assert_eq!(typed.borrow().as_str(), "x gf");
                assert_eq!(favorites.get(), 1);
                assert_eq!(toggled.get(), 1);
                assert_eq!(paused.get(), 1);
                press("\u{1b}");
                assert!(typed.borrow().is_empty());
                assert!(app.get_library_query().is_empty());
                app.invoke_focus_search();
                press("s");
                assert_eq!(typed.borrow().as_str(), "s");
                app.invoke_clear_search();
                app.window().dispatch_event(WindowEvent::PointerPressed {
                    position: practice_corner,
                    button: PointerEventButton::Left,
                });
                app.window().dispatch_event(WindowEvent::PointerReleased {
                    position: practice_corner,
                    button: PointerEventButton::Left,
                });
                press(" ");
                assert_eq!(
                    paused.get(),
                    2,
                    "el foco no regresó a los atajos tras pulsar un control"
                );
                let rows = Rc::new(VecModel::from(vec![LooperRow {
                    key: "source".into(),
                    title: "Looper".into(),
                    count: 1,
                    downloaded: false,
                    cover: Default::default(),
                }]));
                app.set_loopers(ModelRc::from(rows.clone()));
                let mut pixels_with_looper = titled.clone();
                window.request_redraw();
                assert!(window.draw_if_needed(|renderer| {
                    renderer.render(pixels_with_looper.make_mut_slice(), width);
                }));
                let mut row = rows.row_data(0).unwrap();
                let cover = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::clone_from_slice(
                    &vec![240; 32 * 32 * 3],
                    32,
                    32,
                );
                row.cover = slint::Image::from_rgb8(cover);
                rows.set_row_data(0, row);
                let mut pixels_with_cover = pixels_with_looper.clone();
                window.request_redraw();
                assert!(window.draw_if_needed(|renderer| {
                    renderer.render(pixels_with_cover.make_mut_slice(), width);
                }));
                assert_ne!(
                    pixels_with_looper.as_bytes(),
                    pixels_with_cover.as_bytes(),
                    "la miniatura no se dibujó"
                );
                app.set_tablist_rows(ModelRc::new(VecModel::from(vec![TablistRow {
                    title: "Test looper".into(),
                    url: "https://tablist.net/looper/test".into(),
                    path: "looper/test".into(),
                    tags: "DJ · scratch".into(),
                    loops: "2".into(),
                    date: "2025-01-02".into(),
                    downloaded: false,
                }])));
                app.set_tablist_open(true);
                let mut catalog_pixels = pixels_with_cover.clone();
                window.request_redraw();
                assert!(window.draw_if_needed(|renderer| {
                    renderer.render(catalog_pixels.make_mut_slice(), width);
                }));
                assert_ne!(pixels_with_cover.as_bytes(), catalog_pixels.as_bytes());
                assert!(
                    (330..500).all(|y| (15..210)
                        .all(|x| pixels_with_cover.as_slice()[y * width + x]
                            == catalog_pixels.as_slice()[y * width + x])),
                    "la barra lateral debe permanecer visible al abrir Tablist"
                );
                app.set_tablist_open(false);

                app.set_wave_image(slint::Image::from_rgba8(waveform_pixels(
                    &vec![0.6; WAVEFORM_BUCKETS],
                )));
                let mut pixels = titled;
                let mut frames = Vec::with_capacity(60);
                for frame in 0..60 {
                    let start = Instant::now();
                    app.set_position(frame as f32 * 15.0);
                    assert!(window.draw_if_needed(|renderer| {
                        renderer.render(pixels.make_mut_slice(), width);
                    }));
                    frames.push(start.elapsed());
                }
                frames.sort_unstable();
                eprintln!(
                    "Slint 880×560 con onda: p50 {:?}, p95 {:?}",
                    frames[30], frames[56]
                );
                app.set_cue_editable(true);
                app.set_cue_ready(true);
                app.set_track_bpm(120.0);
                app.set_speed(125.0);
                assert_eq!(app.get_effective_bpm(), 150.0);
                app.set_speed(50.0);
                assert_eq!(app.get_effective_bpm(), 60.0);
                app.set_speed(100.0);
                let cues = Rc::new(RefCell::new(Vec::new()));
                let clicked_cues = cues.clone();
                app.on_jump_cue(move |slot| clicked_cues.borrow_mut().push(slot));
                for (test_width, test_height) in [(880, 560), (1280, 800)] {
                    window.set_size(slint::PhysicalSize::new(test_width, test_height));
                    let mut frame =
                        slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(test_width, test_height);
                    cues.borrow_mut().clear();
                    window.request_redraw();
                    assert!(window.draw_if_needed(|renderer| {
                        renderer.render(frame.make_mut_slice(), test_width as usize);
                    }));
                    for y in (200..320).step_by(5) {
                        for x in (20..800).step_by(8) {
                            let position = slint::LogicalPosition::new(x as f32, y as f32);
                            for event in [
                                WindowEvent::PointerPressed {
                                    position,
                                    button: PointerEventButton::Left,
                                },
                                WindowEvent::PointerReleased {
                                    position,
                                    button: PointerEventButton::Left,
                                },
                            ] {
                                app.window().dispatch_event(event);
                            }
                            if (2..=4).all(|slot| cues.borrow().contains(&slot)) {
                                break;
                            }
                        }
                        if (2..=4).all(|slot| cues.borrow().contains(&slot)) {
                            break;
                        }
                    }
                    for slot in 2..=4 {
                        assert!(
                            cues.borrow().contains(&slot),
                            "CUE {slot} no es accesible en {test_width}×{test_height}"
                        );
                    }
                }
                let configured = Rc::new(RefCell::new(Vec::new()));
                let configured_result = configured.clone();
                app.on_configure_custom_random(move |value| {
                    configured_result.borrow_mut().push(value);
                });
                app.set_random_mode(2);
                let mut frame = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(1280, 800);
                window.request_redraw();
                assert!(window.draw_if_needed(|renderer| {
                    renderer.render(frame.make_mut_slice(), 1280);
                }));
                for y in (200..340).step_by(5) {
                    for x in (300..850).step_by(8) {
                        let position = slint::LogicalPosition::new(x as f32, y as f32);
                        for event in [
                            WindowEvent::PointerPressed {
                                position,
                                button: PointerEventButton::Left,
                            },
                            WindowEvent::PointerReleased {
                                position,
                                button: PointerEventButton::Left,
                            },
                        ] {
                            app.window().dispatch_event(event);
                        }
                        if !configured.borrow().is_empty() {
                            break;
                        }
                    }
                    if !configured.borrow().is_empty() {
                        break;
                    }
                }
                assert_eq!(
                    configured.borrow().first().map(SharedString::as_str),
                    Some("10"),
                    "no se pudo aplicar el intervalo personalizado"
                );
                app.set_intro_stage(1);
                let center = slint::LogicalPosition::new(640.0, 400.0);
                press_pointer(center);
                release_pointer(center);
                assert_eq!(
                    app.get_intro_stage(),
                    0,
                    "un clic debe saltar la introducción"
                );

                app.set_intro_stage(1);
                app.invoke_focus_shortcuts();
                app.window().dispatch_event(WindowEvent::KeyPressed {
                    text: "\u{1b}".into(),
                });
                assert_eq!(
                    app.get_intro_stage(),
                    0,
                    "Escape debe saltar la introducción"
                );
            })
            .unwrap()
            .join()
            .unwrap();
    }

    fn wait_for(rx: &mpsc::Receiver<Update>, predicate: impl Fn(&Update) -> bool) -> Update {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let update = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if predicate(&update) {
                return update;
            }
        }
    }

    fn catalog_sample() -> Track {
        Track {
            id: 0,
            title: "Beat 001".into(),
            looper_name: "Looper".into(),
            file_path: "/tmp/beat.wav".into(),
            playback_path: "/tmp/beat.wav".into(),
            exists: true,
            audio_storage: "extracted".into(),
            source_type: "custom".into(),
            source_path: String::new(),
            source_managed: false,
            source_hash: String::new(),
            source_sound_id: 0,
            codec: "wav".into(),
            sample_rate: 44100,
            channels: 2,
            duration_ms: 10000,
            seek_samples: 0,
            trimmed_leading: 0,
            bpm: Some(120.0),
            bpm_confidence: None,
            bpm_source: None,
            primary_cue_ms: 0,
            loop_start_ms: 0,
            loop_end_ms: 10000,
            loop_enabled: true,
            loop_start_frame: 0,
            loop_end_frame: 441000,
            loop_origin: "manual".into(),
            loop_quality: 0.0,
            loop_needs_review: false,
            total_frames: 441000,
            imported_at: 0,
            updated_at: 0,
            favorite: false,
            tags: String::new(),
            last_played_at: None,
        }
    }

    #[test]
    fn navigation_and_random_respect_filtered_and_reordered_views() {
        use rand::SeedableRng;
        let tracks: Vec<_> = (0..32)
            .map(|i| Track {
                id: 100 + i,
                favorite: i % 2 == 0,
                exists: i != 2,
                ..catalog_sample()
            })
            .collect();
        let filter = CatalogFilter::new(&tracks);
        let visible = filter.matching_indices(&tracks, "", &Collection::Favorites, &[]);
        assert_eq!(
            filter.visible_position(&visible, &Collection::Favorites, Some(112)),
            Some(6)
        );
        assert_eq!(
            filter.visible_position(&visible, &Collection::Favorites, Some(111)),
            None
        );
        let playlist = Collection::Playlist(0);
        assert_eq!(
            filter.visible_position(&[12, 4, 8], &playlist, Some(112)),
            Some(0)
        );
        assert!(filter
            .matching_indices(&tracks, "", &playlist, &[])
            .is_empty());

        let mut rng = rand::rngs::StdRng::seed_from_u64(42);
        let mut played = HashSet::new();
        for _ in 0..14 {
            let (next, reset) =
                choose_random(&tracks, &visible, Some(100), &played, &mut rng).unwrap();
            assert!(!reset && next.exists && next.favorite && next.id != 100);
            assert!(played.insert(next.id));
        }
        let (next, reset) = choose_random(&tracks, &visible, Some(100), &played, &mut rng).unwrap();
        assert!(reset && played.contains(&next.id));
    }

    #[test]
    fn lazy_track_rows_follow_edits_and_playlist_order() {
        let mut tracks = vec![
            catalog_sample(),
            Track {
                id: 1,
                ..catalog_sample()
            },
        ];
        let mut filter = CatalogFilter::new(&tracks);
        let view = filter.visible_labels(&tracks, &[1, 0]);
        assert_eq!(view.row_data(0).unwrap().key.as_str(), "1");

        tracks[1].title = "Renombrada".into();
        tracks[1].favorite = true;
        assert!(filter.refresh_track(1, &tracks[1]));
        assert_eq!(
            filter.matching_indices(&tracks, "renombrada", &Collection::Favorites, &[]),
            [1]
        );
        let row = view.row_data(0).unwrap();
        assert_eq!(row.title.as_str(), "Renombrada");
        assert!(row.favorite);

        tracks[1].bpm = Some(125.0);
        filter.refresh_label(1, &tracks[1]);
        assert_eq!(view.row_data(0).unwrap().bpm.as_str(), "125.0");
    }

    #[test]
    fn extending_search_matches_full_scan_even_in_playlist_order() {
        let tracks: Vec<_> = ["Beat 1", "Beat 12", "Beat 123", "Other"]
            .into_iter()
            .enumerate()
            .map(|(index, title)| Track {
                id: index as i64,
                title: title.into(),
                ..catalog_sample()
            })
            .collect();
        let filter = CatalogFilter::new(&tracks);
        let playlists = [Playlist {
            id: 1,
            name: "Reordered".into(),
            track_ids: vec![3, 2, 0, 1],
        }];
        let collection = Collection::Playlist(0);
        let mut visible = filter.matching_indices(&tracks, " 1 ", &collection, &playlists);
        assert_eq!(visible, [2, 0, 1]);
        visible.retain(|&index| filter.matches_query(index, "12"));
        assert_eq!(visible, [2, 1]);
        assert_eq!(
            visible,
            filter.matching_indices(&tracks, "12", &collection, &playlists)
        );
    }

    #[test]
    #[ignore = "manual synthetic catalog benchmark"]
    fn benchmark_catalog_refresh_and_single_row() {
        let sample = catalog_sample();
        for size in [10_000, 100_000] {
            let tracks: Vec<_> = (0..size)
                .map(|id| {
                    let mut track = sample.clone();
                    track.id = id as i64;
                    track.title = format!("Loop {id:06}");
                    track
                })
                .collect();
            let mut filter = CatalogFilter::new(&tracks);
            let target = size as i64 - 1;
            let started = Instant::now();
            for _ in 0..500 {
                std::hint::black_box(
                    tracks
                        .iter()
                        .find(|track| track.id == std::hint::black_box(target)),
                );
            }
            let linear = started.elapsed();
            let started = Instant::now();
            for _ in 0..500 {
                std::hint::black_box(filter.track(&tracks, std::hint::black_box(target)));
            }
            let indexed = started.elapsed();
            eprintln!(
                "{size} tracks: 500 last-track lookups linear {linear:?}, indexed {indexed:?}"
            );
            let visible = filter.matching_indices(&tracks, "", &Collection::All, &[]);
            let started = Instant::now();
            for _ in 0..500 {
                let id = std::hint::black_box(target);
                std::hint::black_box(visible.iter().position(|&i| tracks[i].id == id));
            }
            let scan = started.elapsed();
            let started = Instant::now();
            for _ in 0..500 {
                std::hint::black_box(filter.visible_position(
                    &visible,
                    &Collection::All,
                    Some(std::hint::black_box(target)),
                ));
            }
            eprintln!(
                "{size} tracks: 500 visible positions scan {scan:?}, indexed {:?}",
                started.elapsed()
            );
            let mut rebuild = Vec::new();
            let mut uncached = Vec::new();
            let mut single = Vec::new();
            for _ in 0..10 {
                let start = Instant::now();
                let indices = filter.matching_indices(&tracks, "", &Collection::All, &[]);
                let view = filter.visible_labels(&tracks, &indices);
                for row in 0..30 {
                    std::hint::black_box(view.row_data(row));
                }
                rebuild.push(start.elapsed());
                let start = Instant::now();
                let indices = filter.matching_indices(&tracks, "", &Collection::All, &[]);
                std::hint::black_box(
                    indices
                        .iter()
                        .map(|&i| track_row(&tracks[i]))
                        .collect::<Vec<_>>(),
                );
                uncached.push(start.elapsed());
                let start = Instant::now();
                for (_, index) in visible
                    .iter()
                    .enumerate()
                    .filter(|(_, index)| **index == size / 2)
                {
                    std::hint::black_box(track_row(&tracks[*index]));
                }
                single.push(start.elapsed());
            }
            rebuild.sort_unstable();
            uncached.sort_unstable();
            single.sort_unstable();
            eprintln!(
                "{size} tracks: eager uncached p50 {:?}, lazy (30 rows) p50 {:?}, single row p50 {:?}",
                uncached[5], rebuild[5], single[5]
            );
            let mut candidates = filter.matching_indices(&tracks, "1", &Collection::All, &[]);
            for text in ["12", "123", "1234"] {
                let count = candidates.len();
                let started = Instant::now();
                candidates.retain(|&index| filter.matches_query(index, text));
                let view = filter.visible_labels(&tracks, &candidates);
                for row in 0..30 {
                    std::hint::black_box(view.row_data(row));
                }
                eprintln!(
                    "{size} tracks: search {text:?}, {count} candidates to {} results in {:?}",
                    view.len(),
                    started.elapsed()
                );
            }
        }
    }

    #[test]
    fn worker_opens_existing_library_loads_wav_and_rejects_empty_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        let source = dir.path().join("test.wav");
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36u32 + 1600).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&1600u32.to_le_bytes());
        wav.extend_from_slice(&[0; 1600]);
        wav[844..846].copy_from_slice(&16000i16.to_le_bytes());
        std::fs::write(&source, &wav).unwrap();
        drop(Library::open(&root).unwrap());
        let (commands, rx) = mpsc::channel();
        let (tx, updates) = UpdateSender::channel(None);
        let thread =
            std::thread::spawn(move || worker(rx, tx, player::spawn(), Default::default(), None));
        commands
            .send(Command::Open(dir.path().to_path_buf()))
            .unwrap();
        wait_for(&updates, |u| matches!(u, Update::Error(_)));
        assert!(!dir.path().join("olooper.db").exists());
        commands.send(Command::Open(root.clone())).unwrap();
        match wait_for(&updates, |u| matches!(u, Update::Library(..))) {
            Update::Library(_, tracks) => assert_eq!(tracks.len(), 0),
            _ => unreachable!(),
        }
        let invalid = dir.path().join("broken.swf");
        std::fs::write(&invalid, b"not a SWF").unwrap();
        commands
            .send(Command::ImportConfigured(
                vec![invalid, source.clone()],
                false,
                false,
            ))
            .unwrap();
        let finished = wait_for(&updates, |u| matches!(u, Update::ImportActivity(..)));
        assert!(
            matches!(finished, Update::ImportActivity(_, item, ..) if item.contains("broken.swf"))
        );
        let failure = wait_for(
            &updates,
            |u| matches!(u, Update::ImportEntry(entry) if entry.error),
        );
        assert!(
            matches!(failure, Update::ImportEntry(entry) if entry.item.contains("broken.swf") && !entry.detail.is_empty())
        );
        wait_for(
            &updates,
            |u| matches!(u, Update::ImportEntry(entry) if !entry.error),
        );
        match wait_for(&updates, |u| matches!(u, Update::ImportFinished(_))) {
            Update::ImportFinished(summary) => assert!(summary.contains("añadida"), "{summary}"),
            _ => unreachable!(),
        }
        let mut indexed_tracks = Library::read_tracks(&root).unwrap();
        let indexed_id = indexed_tracks[0].id;
        std::fs::remove_file(&indexed_tracks[0].file_path).unwrap();
        commands.send(Command::Load(indexed_id)).unwrap();
        let missing = wait_for(&updates, |u| matches!(u, Update::MissingAudio(..)));
        assert!(matches!(missing, Update::MissingAudio(_, track) if track.id == indexed_id));
        commands
            .send(Command::ReanalyzeBpm(BpmScope::Library))
            .unwrap();
        let report = wait_for(
            &updates,
            |u| matches!(u, Update::BpmBatchProgress(p, _) if p.done()),
        );
        assert!(matches!(report, Update::BpmBatchProgress(p, files)
            if p.report.total == 1 && files.len() == 1 && files[0].track.id == indexed_id && !files[0].source));
        commands
            .send(Command::RestoreMissing(
                root.clone(),
                indexed_id,
                false,
                source.clone(),
            ))
            .unwrap();
        let restored = wait_for(&updates, |u| matches!(u, Update::AudioRestored(..)));
        assert!(
            matches!(restored, Update::AudioRestored(_, id, false, Ok(())) if id == indexed_id)
        );
        assert!(Library::read_tracks(&root).unwrap()[0].exists);
        commands
            .send(Command::AnalyzeBpm(root.clone(), indexed_id))
            .unwrap();
        match wait_for(&updates, |u| matches!(u, Update::BpmSuggestion(..))) {
            Update::BpmSuggestion(path, id, result) => {
                assert_eq!((path, id), (root.clone(), indexed_id));
                assert!(result.is_ok());
            }
            _ => unreachable!(),
        }
        commands
            .send(Command::SaveBpm(root.clone(), indexed_id, 128.0))
            .unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::BpmSaved(_, _, bpm) if *bpm == 128.0),
        );
        assert_eq!(Library::read_tracks(&root).unwrap()[0].bpm, Some(128.0));
        let index = CatalogFilter::new(&indexed_tracks);
        assert_eq!(
            index.track(&indexed_tracks, indexed_id).unwrap().id,
            indexed_id
        );
        assert!(index.track(&indexed_tracks, i64::MAX).is_none());
        let mut snapshot = indexed_tracks.clone();
        snapshot[0].codec = "mp3".into();
        let changes = HashMap::from([(indexed_id, true), (i64::MAX, false)]);
        reconcile_favorites(&mut snapshot, &index, &changes);
        assert!(snapshot[0].favorite);
        assert_eq!(snapshot[0].codec, "mp3");
        reconcile_favorites(&mut snapshot, &index, &HashMap::from([(indexed_id, false)]));
        assert!(!snapshot[0].favorite);
        indexed_tracks[0].id = indexed_id + 1;
        assert!(index.track(&indexed_tracks, indexed_id).is_none());
        let latest_search = Arc::new(AtomicU64::new(0));
        let obsolete = SearchRevision::next(&latest_search);
        let current = SearchRevision::next(&latest_search);
        assert!(!obsolete.is_current());
        commands
            .send(Command::Search(String::new(), obsolete))
            .unwrap();
        commands
            .send(Command::Search("no-such-track".into(), current))
            .unwrap();
        match wait_for(&updates, |u| matches!(u, Update::SearchTracks(..))) {
            Update::SearchTracks(tracks, revision) => {
                assert!(revision.is_current());
                assert_eq!(tracks.len(), 0);
            }
            _ => unreachable!(),
        }
        commands
            .send(Command::Search(
                String::new(),
                SearchRevision::next(&latest_search),
            ))
            .unwrap();
        let track_id = match wait_for(&updates, |u| matches!(u, Update::SearchTracks(..))) {
            Update::SearchTracks(tracks, _) => {
                assert_eq!(tracks.len(), 1);
                tracks.row_data(0).unwrap().key.parse().unwrap()
            }
            _ => unreachable!(),
        };
        commands.send(Command::ToggleFavorite(track_id)).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::TrackChanged(0, track) if track.favorite),
        );
        commands.send(Command::Favorites).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Tracks(tracks) if tracks.len() == 1),
        );
        commands.send(Command::ToggleFavorite(track_id)).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Tracks(tracks) if tracks.len() == 0),
        );
        commands.send(Command::Playlist(None)).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Tracks(tracks) if tracks.len() == 1),
        );
        commands.send(Command::Load(track_id)).unwrap();
        let generation = match wait_for(&updates, |u| matches!(u, Update::Loaded(..))) {
            Update::Loaded(id, _, generation, _) => {
                assert_eq!(id, track_id);
                generation
            }
            _ => unreachable!(),
        };
        let mut playing = false;
        let mut waveform = false;
        while !playing || !waveform {
            match wait_for(&updates, |u| {
                matches!(
                    u,
                    Update::Waveform(..) | Update::Status(_) | Update::Error(_)
                )
            }) {
                Update::Waveform(owner, Some(pixels)) => {
                    assert_eq!(owner, generation);
                    assert_eq!(pixels.width(), WAVEFORM_BUCKETS as u32);
                    assert!(pixels.as_slice().iter().any(|pixel| pixel.a > 0));
                    waveform = true;
                }
                Update::Status(status) => playing |= status.playing && status.position_frame > 0,
                Update::Waveform(_, None) => panic!("missing waveform"),
                Update::Error(error) => panic!("autoplay failed: {error}"),
                _ => unreachable!(),
            }
        }
        commands.send(Command::ToggleCurrentFavorite).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::TrackChanged(0, track) if track.favorite),
        );
        commands.send(Command::ToggleCurrentFavorite).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::TrackChanged(0, track) if !track.favorite),
        );
        commands.send(Command::ToggleRounds(12)).unwrap();
        wait_for(&updates, |u| matches!(u, Update::RoundGuide(12)));
        commands.send(Command::ConfigureRounds(129)).unwrap();
        wait_for(&updates, |u| matches!(u, Update::Error(_)));
        commands.send(Command::ToggleRounds(16)).unwrap();
        wait_for(&updates, |u| matches!(u, Update::RoundGuide(0)));
        commands.send(Command::ToggleRounds(16)).unwrap();
        wait_for(&updates, |u| matches!(u, Update::RoundGuide(12)));
        commands.send(Command::ConfigureRounds(0)).unwrap();
        wait_for(&updates, |u| matches!(u, Update::RoundGuide(0)));
        commands.send(Command::Pause).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Status(s) if s.loaded && !s.playing),
        );
        let before = Library::open(&root)
            .unwrap()
            .get_track(track_id)
            .unwrap()
            .unwrap()
            .loop_enabled;
        commands.send(Command::ToggleLoop).unwrap();
        commands
            .send(Command::Search(
                String::new(),
                SearchRevision::next(&latest_search),
            ))
            .unwrap();
        wait_for(&updates, |u| matches!(u, Update::SearchTracks(..)));
        let after = Library::open(&root)
            .unwrap()
            .get_track(track_id)
            .unwrap()
            .unwrap()
            .loop_enabled;
        assert_ne!(before, after);
        commands.send(Command::SetCue(track_id, 2, 500.0)).unwrap();
        wait_for(&updates, |u| {
            matches!(
                u,
                Update::CueState(_, true, [Some(0), Some(50), None, None])
            )
        });
        let metadata = Library::open(&root)
            .unwrap()
            .get_serato_metadata(track_id)
            .unwrap();
        assert!(metadata
            .cues
            .iter()
            .any(|cue| cue.slot == 2 && cue.position_ms == 50));
        commands.send(Command::JumpCue(2)).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Status(status) if status.position_ms == 50),
        );
        commands.send(Command::JumpCue(3)).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Message(message) if message.contains("CUE 3 guardado")),
        );
        assert!(Library::open(&root)
            .unwrap()
            .get_serato_metadata(track_id)
            .unwrap()
            .cues
            .iter()
            .any(|cue| cue.slot == 3 && cue.position_ms == 50));
        commands.send(Command::ClearCue(3)).unwrap();
        wait_for(&updates, |u| {
            matches!(
                u,
                Update::CueState(_, true, [Some(0), Some(50), None, None])
            )
        });
        assert!(!Library::open(&root)
            .unwrap()
            .get_serato_metadata(track_id)
            .unwrap()
            .cues
            .iter()
            .any(|cue| cue.slot == 3));
        let destination = dir.path().join("export");
        std::fs::create_dir(&destination).unwrap();
        commands
            .send(Command::ExportTrack(track_id, destination.clone()))
            .unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Message(message) if message.contains("audio exportado")),
        );
        assert_eq!(std::fs::read_dir(destination).unwrap().count(), 1);
        commands.send(Command::ConvertTrack(track_id)).unwrap();
        let result = wait_for(&updates, |u| matches!(u, Update::ImportFinished(_)));
        assert!(
            matches!(result, Update::ImportFinished(message) if message.contains("convertido a MP3"))
        );
        let library = Library::open(&root).unwrap();
        let converted = library.get_track(track_id).unwrap().unwrap();
        assert_eq!(converted.codec, "mp3");
        assert!(!can_convert_to_mp3(&converted));
        assert_eq!(
            cue_state(&library.get_serato_metadata(track_id).unwrap()),
            [Some(0), Some(50), None, None]
        );
        commands
            .send(Command::CreatePlaylist("Prueba".into()))
            .unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Playlists(lists) if lists.iter().any(|name| name == "Prueba")),
        );
        commands.send(Command::AddToPlaylist(0)).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Message(message) if message.contains("añadida")),
        );
        commands.send(Command::Playlist(Some(0))).unwrap();
        match wait_for(&updates, |u| matches!(u, Update::Tracks(_))) {
            Update::Tracks(tracks) => assert_eq!(tracks.len(), 1),
            _ => unreachable!(),
        }
        let playlists = Library::open(&root).unwrap().list_playlists().unwrap();
        assert_eq!(playlists[0].track_ids.len(), 1);
        commands.send(Command::Playlist(None)).unwrap();
        wait_for(&updates, |u| matches!(u, Update::Tracks(_)));
        let other = dir.path().join("other.wav");
        let mut other_wav = wav.clone();
        let last = other_wav.len() - 1;
        other_wav[last] = 1;
        std::fs::write(&other, other_wav).unwrap();
        commands
            .send(Command::ImportConfigured(vec![other], false, false))
            .unwrap();
        wait_for(&updates, |u| matches!(u, Update::ImportFinished(_)));
        commands.send(Command::RandomNow).unwrap();
        let other_id = match wait_for(&updates, |u| matches!(u, Update::Loaded(..))) {
            Update::Loaded(id, _, _, _) => id,
            _ => unreachable!(),
        };
        assert_ne!(other_id, track_id);
        commands.send(Command::AddToPlaylist(0)).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Message(message) if message.contains("añadida")),
        );
        commands.send(Command::Playlist(Some(0))).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Tracks(rows) if rows.len() == 2),
        );
        commands
            .send(Command::MovePlaylistTrack(other_id, -1))
            .unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Tracks(rows) if rows.len() == 2 && rows.row_data(0).unwrap().key == other_id.to_string()),
        );
        assert_eq!(
            Library::open(&root).unwrap().list_playlists().unwrap()[0].track_ids,
            vec![other_id, track_id]
        );
        commands.send(Command::ConfigureRandom(Some(2))).unwrap();
        wait_for(&updates, |u| matches!(u, Update::RandomStatus(true, _)));
        commands.send(Command::ConfigureRandom(None)).unwrap();
        wait_for(&updates, |u| matches!(u, Update::RandomStatus(false, _)));
        commands.send(Command::DeletePlaylist(0)).unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Message(message) if message.contains("Playlist eliminada")),
        );
        assert!(Library::open(&root)
            .unwrap()
            .list_playlists()
            .unwrap()
            .is_empty());
        let managed = Library::open(&root)
            .unwrap()
            .get_track(other_id)
            .unwrap()
            .unwrap()
            .file_path;
        commands
            .send(Command::DeleteTrack(other_id, false))
            .unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Message(message) if message == "Eliminado de la biblioteca."),
        );
        assert!(PathBuf::from(managed).exists());
        assert!(Library::open(&root)
            .unwrap()
            .get_track(other_id)
            .unwrap()
            .is_none());
        assert_eq!(std::fs::read(source).unwrap(), wav);
        drop(commands);
        thread.join().unwrap();
    }

    #[test]
    fn deleting_downloaded_looper_removes_managed_audio_even_if_preserve_was_requested() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("library");
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(36u32 + 1600).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&1600u32.to_le_bytes());
        wav.extend_from_slice(&[0; 1600]);
        let library = Library::open(&root).unwrap();
        let report = library.import_tablist_track(
            "Descargado",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "https://tablist.net/looper/test",
            "loop-1",
            "Pista",
            "wav",
            &wav,
            None,
        );
        assert!(report.added, "{:?}", report.error);
        let track = library
            .get_track(report.track_id.unwrap())
            .unwrap()
            .unwrap();
        let path = PathBuf::from(&track.file_path);
        assert!(looper_rows(&[track])[0].downloaded);
        drop(library);
        let (commands, rx) = mpsc::channel();
        let (tx, updates) = UpdateSender::channel(None);
        let thread =
            std::thread::spawn(move || worker(rx, tx, player::spawn(), Default::default(), None));
        commands.send(Command::Open(root.clone())).unwrap();
        wait_for(&updates, |u| matches!(u, Update::Library(..)));
        commands
            .send(Command::DeleteLooper(
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
                false,
            ))
            .unwrap();
        wait_for(
            &updates,
            |u| matches!(u, Update::Message(message) if message == "Eliminado de la biblioteca."),
        );
        assert!(!path.exists());
        assert!(Library::read_tracks(&root).unwrap().is_empty());
        drop(commands);
        thread.join().unwrap();
    }

    #[test]
    fn create_library_only_in_empty_folder() {
        let temp = tempfile::tempdir().unwrap();
        let occupied = temp.path().join("occupied");
        let empty = temp.path().join("empty");
        std::fs::create_dir(&occupied).unwrap();
        std::fs::create_dir(&empty).unwrap();
        std::fs::write(occupied.join("keep.txt"), b"keep").unwrap();
        let (commands, rx) = mpsc::channel();
        let (tx, updates) = UpdateSender::channel(None);
        let thread =
            std::thread::spawn(move || worker(rx, tx, player::spawn(), Default::default(), None));
        commands.send(Command::Create(occupied.clone())).unwrap();
        wait_for(&updates, |u| matches!(u, Update::Error(_)));
        assert!(!occupied.join("olooper.db").exists());
        assert_eq!(std::fs::read(occupied.join("keep.txt")).unwrap(), b"keep");
        commands.send(Command::Create(empty.clone())).unwrap();
        wait_for(&updates, |u| matches!(u, Update::Library(..)));
        assert!(empty.join("olooper.db").is_file());
        drop(commands);
        thread.join().unwrap();
    }

    #[test]
    fn imports_synthetic_swf_without_modifying_source() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("library");
        drop(Library::open(&root).unwrap());
        let mut tag = olooper_core::import::fixture::define_sound_tag(
            23,
            olooper_core::import::swf::FORMAT_ADPCM,
            &[0, 0, 0, 0],
        );
        tag[5..9].copy_from_slice(&2u32.to_le_bytes());
        let swf = olooper_core::import::fixture::fws_file(10, &tag);
        let source = temp.path().join("looper.swf");
        std::fs::write(&source, &swf).unwrap();
        let (commands, rx) = mpsc::channel();
        let (tx, updates) = UpdateSender::channel(None);
        let thread =
            std::thread::spawn(move || worker(rx, tx, player::spawn(), Default::default(), None));
        commands.send(Command::Open(root.clone())).unwrap();
        wait_for(&updates, |u| matches!(u, Update::Library(..)));
        commands
            .send(Command::ImportConfigured(
                vec![source.clone()],
                false,
                false,
            ))
            .unwrap();
        match wait_for(&updates, |u| matches!(u, Update::ImportFinished(_))) {
            Update::ImportFinished(summary) => assert!(summary.contains("1 añadidas"), "{summary}"),
            _ => unreachable!(),
        }
        let library = Library::open(&root).unwrap();
        let tracks = library.list_tracks().unwrap();
        assert_eq!(tracks.len(), 1);
        let mut other = tracks[0].clone();
        other.id += 1;
        let mut missing = other.clone();
        missing.id += 1;
        missing.exists = false;
        let choices = vec![tracks[0].clone(), other.clone(), missing];
        let mut rng = rand::rng();
        let mut played = HashSet::new();
        assert_eq!(
            random_candidate(
                &choices,
                &[0, 1, 2, 99],
                Some(tracks[0].id),
                &mut played,
                &mut rng
            )
            .unwrap()
            .id,
            other.id
        );
        assert!(
            random_candidate(&choices, &[0, 2], Some(tracks[0].id), &mut played, &mut rng)
                .is_none()
        );
        let mut third = other.clone();
        third.id += 10;
        let cycle = vec![tracks[0].clone(), other, third];
        let mut current = cycle[0].id;
        let mut played = HashSet::from([current]);
        for expected_seen in 2..=3 {
            let next = random_candidate(&cycle, &[0, 1, 2], Some(current), &mut played, &mut rng)
                .unwrap()
                .id;
            assert!(!played.contains(&next));
            played.insert(next);
            current = next;
            assert_eq!(played.len(), expected_seen);
        }
        let (_, reset_cycle) =
            choose_random(&cycle, &[0, 1, 2], Some(current), &played, &mut rng).unwrap();
        assert!(reset_cycle);
        assert_eq!(played.len(), 3, "prefetch must not reset the history");
        let next = random_candidate(&cycle, &[0, 1, 2], Some(current), &mut played, &mut rng)
            .unwrap()
            .id;
        assert_ne!(next, current);
        assert_eq!(played, HashSet::from([current]));
        assert_eq!(tracks[0].audio_storage, "embedded");
        assert!(!tracks[0].source_managed);
        assert_eq!(
            PathBuf::from(&tracks[0].file_path).canonicalize().unwrap(),
            source.canonicalize().unwrap()
        );
        assert_eq!(
            tracks[0].playback_path,
            format!("embedded:{}", tracks[0].id)
        );
        assert!(
            library
                .playback_request(tracks[0].id)
                .unwrap()
                .decode()
                .unwrap()
                .frames()
                > 0
        );
        assert_eq!(std::fs::read(&source).unwrap(), swf);
        let relocated = temp.path().join("moved.swf");
        std::fs::rename(&source, &relocated).unwrap();
        let mut embedded = tracks[0].clone();
        embedded.exists = false;
        let mut extracted = embedded.clone();
        extracted.id += 1;
        extracted.audio_storage = "extracted".into();
        extracted.file_path = temp.path().join("beat.wav").display().to_string();
        extracted.exists = true;
        let entries =
            bpm_batch::missing_files(&[embedded, extracted], &[tracks[0].id, tracks[0].id + 1]);
        assert_eq!(entries.len(), 1);
        assert!(entries[0].source);
        commands
            .send(Command::ReanalyzeBpm(BpmScope::Looper {
                source_hash: tracks[0].source_hash.clone(),
            }))
            .unwrap();
        let report = wait_for(
            &updates,
            |u| matches!(u, Update::BpmBatchProgress(p, _) if p.done()),
        );
        assert!(matches!(report, Update::BpmBatchProgress(p, files)
            if p.report.total == 1 && files.len() == 1 && files[0].source));
        commands
            .send(Command::RestoreMissing(
                root,
                tracks[0].id,
                true,
                relocated.clone(),
            ))
            .unwrap();
        let restored = wait_for(&updates, |u| matches!(u, Update::AudioRestored(..)));
        assert!(matches!(
            restored,
            Update::AudioRestored(_, _, true, Ok(()))
        ));
        assert_eq!(std::fs::read(relocated).unwrap(), swf);
        drop(commands);
        thread.join().unwrap();
    }

    #[test]
    fn mixed_import_applies_copy_option_to_each_looper_once() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("library");
        let folder = temp.path().join("inputs");
        std::fs::create_dir(&folder).unwrap();
        drop(Library::open(&root).unwrap());
        let mut sources = Vec::new();
        let nested = folder.join("nested");
        std::fs::create_dir(&nested).unwrap();
        let individual = temp.path().join("23.swf");
        for (id, path) in [
            (21, folder.join("21.swf")),
            (22, nested.join("22.swf")),
            (23, individual.clone()),
        ] {
            let mut tag = olooper_core::import::fixture::define_sound_tag(
                id,
                olooper_core::import::swf::FORMAT_ADPCM,
                &[0, 0, 0, 0],
            );
            tag[5..9].copy_from_slice(&2u32.to_le_bytes());
            let swf = olooper_core::import::fixture::fws_file(10, &tag);
            std::fs::write(&path, &swf).unwrap();
            sources.push((path, swf));
        }
        let (commands, rx) = mpsc::channel();
        let (tx, updates) = UpdateSender::channel(None);
        let thread =
            std::thread::spawn(move || worker(rx, tx, player::spawn(), Default::default(), None));
        commands.send(Command::Open(root.clone())).unwrap();
        wait_for(&updates, |u| matches!(u, Update::Library(..)));
        commands
            .send(Command::ImportConfigured(
                vec![folder, nested, individual, sources[0].0.clone()],
                false,
                true,
            ))
            .unwrap();
        let result = wait_for(&updates, |u| matches!(u, Update::ImportFinished(_)));
        if let Update::ImportFinished(summary) = result {
            assert!(!summary.contains("Error:"), "{summary}");
        }
        let tracks = Library::open(&root).unwrap().list_tracks().unwrap();
        assert_eq!(tracks.len(), 3);
        assert!(tracks
            .iter()
            .all(|track| track.source_managed && track.audio_storage == "embedded"));
        for (path, swf) in sources {
            assert_eq!(std::fs::read(path).unwrap(), swf);
        }
        drop(commands);
        thread.join().unwrap();
    }
}
