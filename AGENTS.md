# Agent Instructions

oLooper-R is an experimental Rust application: Slint UI in `crates/olooper-slint/`, shared backend in `crates/olooper-core/`, and Tablist helper in `crates/olooper-tablist-wry/`. Wry uses a hidden webview for the service's App Check; do not bypass protections. Historical documentation may refer to the removed React/Tauri app. MSRV is 1.89.

## Checks

- `cargo test --locked --manifest-path crates/olooper-core/Cargo.toml`
- `cargo test --locked --manifest-path crates/olooper-slint/Cargo.toml`
- `cargo test --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml`
- Run `cargo fmt --manifest-path <crate>/Cargo.toml -- --check` for each crate.
- The ignored real SWF regression uses `OLOOPER_TURNTABLE_FIXTURE=/path/to/file.swf cargo test --locked --manifest-path crates/olooper-core/Cargo.toml -- --ignored turntable_fixture`. Real samples belong in gitignored `loopersFlash/`.
- See README and `docs/prototipo-slint.md` for running Slint and the Wry helper. Do not claim physical-device, Windows, GUI, or network validation from automated tests alone.

## Architecture and safety

- Core owns the audio engine, SQLite library/migrations, parsers, waveform and tempo analysis, import workers and MIDI. The library root owns its catalog and managed assets. Preserve SQLite WAL, busy timeout, import cancellation and safe worker concurrency.
- Source-backed tracks use `audio_storage = "embedded"` and virtual `embedded:<id>` paths; never materialize audio for playback. Container copying is opt-in. CUE 1 is fixed; managed audio tags are the source of truth for other CUEs. Preserve Serato saved loops and validated atomic writes.
- Never execute imported SWF/EXE files. Preserve parsing limits, path sanitization, symlink protections and safe staged writes. Never delete original sources or external custom audio when removing library entries. Do not delete unknown files in managed folders.
- For non-trivial features update `specs/` and record lasting architectural decisions in `docs/adr/`; add regression tests for parsing, persistence and security changes. Historical audit and release records are evidence, not current build instructions.
- Preserve user libraries, `.dev/`, `dist/`, `promo/`, and existing application bundles. Do not overwrite or delete bundles without explicit permission. Keep local data and build artifacts out of commits.
- macOS builds are unsigned/unnotarized; do not introduce signing secrets or alter this distribution policy without revisiting ADR 0026. Hardware MIDI, audio routing and Windows require separate validation. Project code is MIT; preserve Slint attribution on public download pages under its royalty-free desktop license.
