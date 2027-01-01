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

- [oLooper-R 0.9.4 para macOS Intel y Windows x64](https://github.com/dknalca/oLooper-R/releases/tag/v0.9.4):
  app para Mac Intel y ZIP portable para Windows; ambos experimentales.
- [oLooper-R 0.9.2 para macOS Intel y Apple Silicon](https://github.com/dknalca/oLooper-R/releases/tag/v0.9.2):
  paquete Universal 2, sin firmar ni notarizar; requiere macOS 11 o posterior.
- [oLooper-R 0.9.1 para Windows x64](https://github.com/dknalca/oLooper-R/releases/tag/v0.9.1):
  instalador por usuario o portable de un solo ejecutable.
- [oLooper-R 0.9.0 para Mac Intel](https://github.com/dknalca/oLooper-R/releases/tag/v0.9.0):
  requiere macOS 11 o posterior.

Las versiones son experimentales y no están firmadas; macOS tampoco está
notarizada. Windows puede mostrar un aviso de SmartScreen. Tablist requiere
Microsoft Edge WebView2 Runtime y conexión a internet.

La versión portable se extrae temporalmente al ejecutarse. En el primer inicio,
elige una biblioteca existente o crea una nueva en una carpeta externa; las
preferencias permanecen en el equipo. Las bibliotecas nuevas creadas desde el
portable pueden trasladarse, pero los archivos originales externos y carpetas
vinculadas no se trasladan automáticamente. Al importar SWF/EXE, extrae el audio
o copia la fuente para llevarla contigo. Cierra la aplicación antes de expulsar
el USB y conserva copias de seguridad.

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

Para empaquetar el instalador o el ejecutable portable se requiere NSIS:

```powershell
.\scripts\build-windows-installer.ps1
.\scripts\build-windows-single-file.ps1
```

### Pruebas

```sh
cargo test --locked --manifest-path crates/olooper-core/Cargo.toml
cargo test --locked --manifest-path crates/olooper-slint/Cargo.toml
cargo test --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml
```

La aplicación sigue siendo experimental. El comportamiento de Windows,
dispositivos de audio y MIDI requiere validación física. Los paquetes no están
firmados; macOS tampoco está notarizado. La publicación del ZIP de prueba de
Windows se ejecuta manualmente desde GitHub Actions.

Para más detalles sobre funciones, seguridad y limitaciones, consulta
[el prototipo Slint](docs/prototipo-slint.md) y el
[índice de documentación](docs/README.md).

El código de oLooper-R se publica bajo la [licencia MIT](LICENSE). Slint se utiliza bajo su [licencia royalty-free para aplicaciones de escritorio](https://github.com/slint-ui/slint/blob/v1.12.1/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md). Las demás dependencias conservan sus propias licencias.

Interfaz creada con [Slint](https://slint.dev/).

Los documentos y decisiones anteriores son registros históricos y pueden describir la arquitectura React/Tauri retirada. El [README anterior](docs/README-tauri-historico.md) se conserva como referencia histórica, no como instrucciones vigentes.

