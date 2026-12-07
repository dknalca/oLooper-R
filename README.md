# oLooper-R

Prototipo de reproductor y biblioteca de loops con interfaz nativa Slint y núcleo Rust. La integración con Tablist utiliza un auxiliar Wry con un webview para App Check; no requiere Tauri ni React.

## Desarrollo

Se requiere Rust 1.89 o posterior y las dependencias de sistema de audio y ventanas de la plataforma. En macOS:

```sh
cargo build --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml
cargo build --locked --manifest-path crates/olooper-slint/Cargo.toml
cp crates/olooper-tablist-wry/target/debug/olooper-tablist-wry crates/olooper-slint/target/debug/oLooper-Tablist
cargo run --locked --manifest-path crates/olooper-slint/Cargo.toml
```

En Windows el auxiliar se llama `oLooper-Tablist.exe`. Consultar [el prototipo Slint](docs/prototipo-slint.md) para funciones, pruebas y limitaciones. Abrir una copia de la biblioteca para pruebas: abrirla puede aplicar migraciones o recuperación.

```sh
cargo test --locked --manifest-path crates/olooper-core/Cargo.toml
cargo test --locked --manifest-path crates/olooper-slint/Cargo.toml
cargo test --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml
```

La aplicación sigue siendo experimental. MIDI, dispositivos de audio y Windows requieren validación física; Slint requiere revisión de licencia antes de distribuir. Los paquetes macOS de prueba no están firmados ni notarizados. No existen actualmente flujos de publicación automatizados.

Los documentos y decisiones anteriores son registros históricos y pueden describir la arquitectura React/Tauri retirada. El [README anterior](docs/README-tauri-historico.md) se conserva como referencia histórica, no como instrucciones vigentes.
