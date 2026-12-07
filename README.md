# oLooper-R

Prototipo de reproductor y biblioteca de loops con interfaz nativa Slint y núcleo Rust. La integración con Tablist utiliza un auxiliar Wry con un webview para App Check; no requiere Tauri ni React.

![Biblioteca, forma de onda y marcadores CUE](docs/screenshots/slint-waveform-cue.png)

<details>
<summary>Más capturas: audio, MIDI y atajos</summary>

| Salida de audio | Asignación MIDI | Atajos |
| --- | --- | --- |
| ![Configuración de salida de audio](docs/screenshots/slint-audio.png) | ![Ventana de asignación MIDI](docs/screenshots/slint-midi.png) | ![Atajos de teclado](docs/screenshots/slint-atajos.png) |

</details>

## Descarga

[oLooper-R 0.9.0 para Mac Intel](https://github.com/dknalca/oLooper-R/releases/tag/v0.9.0). Requiere macOS 11 o posterior.

La aplicación de macOS no está firmada ni notarizada. Actualmente no hay
instalador Windows publicado. El código y las aplicaciones de prueba locales
pueden contener cambios posteriores que todavía no forman parte de la versión
0.9.0 publicada.

## Funciones

- Biblioteca, búsqueda, favoritas y playlists; reproducción en bucle, Random,
  forma de onda, CUE y ajuste manual o Tap tempo de BPM.
- Importación de audio y de SWF/EXE sin ejecutar los archivos. Es posible
  reproducir desde el contenedor original sin extraer ni copiar el audio;
  mantener ese archivo accesible es necesario para reproducirlo.
- Descargas de Tablist con el auxiliar Wry y su webview para App Check. El
  servicio necesita conexión y su disponibilidad no está garantizada.
- Selección de salida de audio, par estéreo, frecuencia y búfer; prueba L/R.
  MIDI permite dos asignaciones por acción para una entrada conectada.
- Preferencias de pantalla, atajos y portada ampliada durante la reproducción.

Usa una **copia de prueba de la biblioteca**: abrirla puede aplicar migraciones
o recuperación y las importaciones y ediciones modifican su contenido. El
ruteo con interfaces físicas, MIDI y Windows requieren validación independiente.

## Desarrollo

Se requiere Rust 1.89 o posterior y las dependencias de sistema de audio y ventanas de la plataforma. En macOS:

```sh
cargo build --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml
cargo build --locked --manifest-path crates/olooper-slint/Cargo.toml
cp crates/olooper-tablist-wry/target/debug/olooper-tablist-wry crates/olooper-slint/target/debug/oLooper-Tablist
cargo run --locked --manifest-path crates/olooper-slint/Cargo.toml
```

### Compilar y probar en Windows

Se necesita Rust con el toolchain MSVC, las herramientas de compilación de
C++ de Visual Studio y Microsoft Edge WebView2 Runtime para Tablist. Desde
PowerShell, situado en la raíz del código:

```powershell
cargo build --release --locked --manifest-path crates/olooper-slint/Cargo.toml
cargo build --release --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml
Copy-Item crates/olooper-tablist-wry/target/release/olooper-tablist-wry.exe `
  crates/olooper-slint/target/release/oLooper-Tablist.exe
.\crates\olooper-slint\target\release\olooper-slint.exe
```

El auxiliar debe estar junto al ejecutable principal con ese nombre. Estos
comandos generan una aplicación de prueba **sin instalador**; no se ha
validado su funcionamiento interactivo en Windows. Una copia del repositorio
solo incluye los cambios que se hayan subido a la rama utilizada.

### Pruebas

```sh
cargo test --locked --manifest-path crates/olooper-core/Cargo.toml
cargo test --locked --manifest-path crates/olooper-slint/Cargo.toml
cargo test --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml
```

La aplicación sigue siendo experimental. MIDI, dispositivos de audio y Windows requieren validación física. Los paquetes macOS no están firmados ni notarizados. No existen actualmente flujos de publicación automatizados.

Para más detalles sobre funciones, seguridad y limitaciones, consulta
[el prototipo Slint](docs/prototipo-slint.md) y el
[índice de documentación](docs/README.md).

El código de oLooper-R se publica bajo la [licencia MIT](LICENSE). Slint se utiliza bajo su [licencia royalty-free para aplicaciones de escritorio](https://github.com/slint-ui/slint/blob/v1.12.1/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md). Las demás dependencias conservan sus propias licencias.

Los documentos y decisiones anteriores son registros históricos y pueden describir la arquitectura React/Tauri retirada. El [README anterior](docs/README-tauri-historico.md) se conserva como referencia histórica, no como instrucciones vigentes.

<a href="https://slint.dev/"><img src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-whitebg.png" alt="Made with Slint" width="70"></a>
