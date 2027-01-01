# Release notes

## 0.9.4 — oLooper-R para macOS y Windows (experimental)

- Mostrar los dos controles MIDI de cada acción en columnas independientes.
- Aprender o sustituir individualmente el control de cada columna MIDI.
- Alternar el reloj del reproductor entre posición/duración y tiempo restante
  de pista.
- Mostrar el BPM original y el efectivo en la onda; pulsarlos abre el ajuste de
  la pista activa, también cuando está filtrada en la biblioteca.
- Evitar repeticiones en Random hasta agotar las pistas disponibles de la vista
  actual, tanto al usarlo manualmente como con temporizador.
- Permitir borrar cada control MIDI por separado, impedir reasignaciones
  silenciosas entre acciones y resaltar la acción que recibe un evento.

- Mejorar la navegación por teclado, la búsqueda y los menús contextuales de
  biblioteca, loopers, pistas y CUE. Versión local de prueba; no publicada.
- Ignorar cabeceras Flash sin bloques de audio y distinguir el límite de
  duración del límite de memoria en la decodificación.
- Subir el límite de duración de práctica a 16:00.
- Integrar actualizaciones de dependencias y seguridad de la rama principal;
  mantener el detector de loops de 0.9.3 sin la corrección por orden de pistas.
- Guardar localmente el tiempo de práctica de forma optativa y mostrar la racha
  de días consecutivos junto al contador.
- Añadir estadísticas por periodos de 7, 30 y 90 días, con gráfica diaria,
  comparación con el periodo anterior, media y mejor día.
- Se publican paquetes experimentales sin firma: macOS Universal 2 (Intel y
  Apple Silicon) y Windows x64 portable. La interfaz en Apple Silicon, Windows
  y los dispositivos físicos requieren validación independiente; macOS no está
  notarizado.

## 0.9.2 — macOS Universal 2

- Refine weak automatic BPM estimates with analyzed tempo history from the same
  embedded SWF/EXE container; manual BPMs and unrelated sources remain untouched.
- Prefer the supported two-bar reading over a one-bar octave when the rhythm is
  ambiguous, while keeping the confidence capped.
- Build an unsigned, unnotarized macOS Universal 2 package for Intel and Apple
  Silicon. Windows and physical MIDI/audio still require separate validation.

## 0.9.1 — Windows experimental

- Add a per-user Windows x64 installer and a single-file portable launcher.
- Add a dark, aligned Windows menu, a branded startup animation and a window icon;
  release builds no longer open a console.
- Allow new portable libraries to follow a changed root while preserving external
  paths; refuse relocation when quarantine recovery is pending. Warn about
  imports that depend on external SWF/EXE sources.
- Windows GUI, physical audio/MIDI, Tablist network behavior and moving a USB
  between machines require additional validation. Windows packages are unsigned.

## 0.9.0 — oLooper-R

- Replace the former React/Tauri application with a native Slint interface, a
  shared Rust core and a Wry Tablist helper. The helper still uses a webview
  for App Check; it does not bypass the service's protections.
- Publish an unsigned, unnotarized Intel macOS build. Windows, physical MIDI
  devices and audio routing require separate validation.
- Improve automatic loop BPM estimates with onset smoothing and more cautious
  scoring; manual BPM values remain protected. See the
  [current documentation](docs/README.md) for features and limitations.

The following entries describe the earlier React/Tauri application and are
retained for historical reference; they do not imply feature parity in Slint.

## 0.8.1

- Reduce redundant catalog, cover, polling and waveform work with bounded caches,
  scoped file checks and cooperative cancellation. Preserve audio samples,
  playback ownership and existing cache/security bounds.
- Reuse owned decode buffers where possible, avoid unnecessary PCM copies and
  retain current DSP and output behavior.
- Split complex UI workflows into focused components and hooks, with regression
  coverage for playback, imports, device routing, library navigation and waveforms.
- Add a portable built-in Rane 72 MIDI preset from the recovered 11-control map.
  Existing empty templates refresh automatically; customized maps are preserved.
- Add the standalone FreeScratch promotional preview and rendering sources.
- Keep catalog schema v11; no database migration or library compatibility change.

## 0.8.0

- Align automatic Random changes to the complete loop ending nearest the chosen
  interval, accounting for current region, position and pitch (59 s at 2 min →
  1:58). Native prepared handoff avoids cutting the lap; manual Random/R remains
  immediate, and pausing freezes the countdown.

- Remember imported source folders and their import options. Rescan from Folder,
  a looper menu, or a missing-audio prompt to discover new/changed containers and
  remove only missing audio entries, retaining surviving extracted loops/copies.
- Move My Library / Discover loopers into the library-pane header and keep BPM
  values on one row with compact loop titles.

- Add reanalysis of automatic BPMs for one looper, a playlist, or the full
  library, with progress/cancellation and preservation of confirmed/file BPMs.
- Estimate 4/4 looper tempo from canonical PCM duration and expose a read-only
  per-track suggestion. Metadata editing offers stable Half/Detected/Double
  choices; double-clicking a library BPM opens the editor without playing the row.
- Add a looper-cover screensaver after a configurable period of
  window-local inactivity (enabled by default after two minutes); choose a delay from 1 to 60
  minutes in Preferences. The app menu opens Preferences with ⌘, on macOS.
- Default SWF/EXE imports to source playback without extracting audio or copying
  the looper. Extraction and source copying remain explicit choices.
- Fix manual BPM/tag synchronization races; CUE writes no longer turn automatic
  estimates into protected tags. Playback metadata preserves BPM provenance and
  confidence, and stale root/generation events cannot update another library.
- Throttle BPM progress IPC to 150 ms while always publishing exact terminal
  counts. Disable idle-cover observers/listeners when the feature is off.
- Add bounded Next/Random prefetch and MIDI map presets/import/export.
- Harden import parsing, audio-memory budgets, waveform caches, atomic metadata
  writes and library recovery. Use one pnpm lockfile and Node 24 / Rust 1.89.
- Fix startup quote centering during its fade transition.
- The library schema migrates to v11. Older app versions cannot open an upgraded
  catalog; use v0.8.0 on each machine sharing that library.

## 0.7.1

- Browse collections and loops using the keyboard arrows, a MIDI encoder, or
  separate MIDI Up/Down buttons. Intro/Right enters and plays; Back/Left returns.
- Keep the focused collection and loop visible; loop navigation wraps at both ends.
- Add MIDI mappings for Random Loop, volume ±5%, and metronome toggle.

## 0.7.1-preview.2 (MIDI library navigation)

- Navigate library collections and loops with keyboard arrows, MIDI encoder, or
  MIDI Up/Down buttons. Right/Intro enters and plays; Left/Back returns.
- Keep the focused collection and loop visible while browsing; loop navigation
  wraps at both ends.
- Add MIDI mappings for Random Loop, volume ±5%, and metronome toggle; remove
  seek, loop toggle, AUTO, and speed mappings from MIDI Options.
- Add a quick x64 debug executable build mode and avoid rewriting unchanged icons.

## 0.7.1-preview.1 (MIDI controller preview)

- Browse library collections and loops from MIDI with a relative encoder and
  Intro/Back buttons. Intro enters a collection, then loads and plays the
  selected loop; Back returns to the collection list.
- Support repeated relative encoder CC values while keeping button CC actions
  edge-triggered.

## 0.7.0

- Refresh the practice workspace with clearer visual hierarchy, accessible tab
  navigation, direct Audio/MIDI/shortcut controls, and helpful library empty states.
- Import SWF and EXE loopers from one mixed-file selector or recursively scan a
  folder; show the number of loopers before importing.
- Make copying a looper source into the library optional for both extracted and
  source-backed imports. Copying defaults off and can be overridden per import.
- Fix Flash ADPCM decoding for 4096-frame blocks, restoring extraction of the
  70 tracks in the turntable training looper.
- Speed up source-backed playback by parsing only the requested sound and
  skipping repeated BPM analysis, unrelated audio, and cover decoding.
- Preserve MP3 gapless sample trimming and validate large sources with bounded reads.

## 0.6.4

- Fix the Pitch speed control so tempo and pitch change immediately during
  playback, before output-mixer sample-rate conversion.
- Keep Pitch Lock hidden; the **Pitch** label remains beside the 50–200% control.
- Refresh the README screenshots with the current library, audio-output, and MIDI views.

## 0.6.3

- Ask for the import mode each time SWF/EXE files are selected or dropped:
  extract their audio or play directly from the managed source copy.
- Restore the **PITCH LOCK** toggle beside the pitch/speed control.
- Confirm looper removal in an in-app dialog that lists the managed SWF/EXE,
  extracted/downloaded audio, and cover files that may be removed.
- Delete managed container copies and extracted audio when removing the final
  referencing looper, while preserving original files outside the library.
- Fix deletion for groups containing both extracted and source-backed tracks;
  restore staged files if catalog deletion fails.
- Expand regression tests for SWF/EXE playback and removal, and add Windows CI
  coverage for x64 tests and installer generation.

## 0.6.2

- Fixed **Reveal audio file** on Windows: files are selected in Explorer and
  folders open directly, including paths canonicalized with the Windows
  extended-length prefix.

## 0.6.1

- Fixed looper selection on Windows when pointer capture is active for sidebar
  reordering; clicking a looper opens its tracks again.

## 0.6.0

- Added an **ALL** collection, ordered playlists, and persistent looper ordering.
- Added a routed four-beat metronome and an immediate **Next random** practice
  control.
- Improved BPM confidence reporting and added review prompts for uncertain
  estimates.
- Added on-demand conversion of managed WAV loops to verified 320 kbps MP3.
- Added macOS drag-out copies for library audio and expanded internal drag-and-
  drop targets.
- Added a startup intro with a rotating selection of scratcher quotes.
- Migrates existing libraries through SQLite schema version 8 without copying
  audio into playlists.

### Downloads

- macOS: Universal 2 unsigned DMG for Intel and Apple silicon.
- Windows: x64 NSIS installer, built from the `v0.6.0` tag using the Windows
  release workflow.

The macOS DMG and Windows installer are unsigned. macOS Gatekeeper and Windows
SmartScreen may show first-launch prompts.
