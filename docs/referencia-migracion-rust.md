# Referencia inicial de migración a Rust

> **Registro histórico de la migración:** los apartados siguientes describen
> etapas anteriores, no el estado actual. La aplicación ya utiliza Slint y un
> auxiliar Wry; React y Tauri se retiraron del repositorio. Consulta el
> [índice de documentación](README.md) y el [prototipo actual](prototipo-slint.md).

## Estado actual: extracción de los trabajadores

La cola y el despacho de importaciones SWF/EXE, audio personalizado y Tablist, sus informes parciales y recuperación ante pánico están en `olooper_core::import_jobs`. El procesamiento de reanálisis por lotes está en `olooper_core::bpm_jobs`. Tauri conserva la emisión de eventos y el proveedor de Tablist: la consulta protegida todavía utiliza un webview oculto para Firebase App Check y las descargas siguen usando las validaciones del adaptador. Un frontend nativo necesita implementar un proveedor compatible; no se ha demostrado una alternativa sin webview.

Las pruebas nuevas importan SWF y EXE sintéticos con audio incrustado, copia administrada y decodificación, sin ejecutar el proyector; comprueban que los originales permanecen intactos. Otra importa audio mediante un proveedor Tablist simulado y conserva un error de descarga parcial; otra verifica la notificación de un pánico del proveedor. En macOS Intel pasaron 295 pruebas unitarias y tres de integración del núcleo, y 36 de la aplicación; cuatro del núcleo quedaron ignoradas por requerir muestras externas. Pasaron los doctests, clippy de la aplicación y `git diff --check`. El árbol de dependencias del núcleo para todos los targets no muestra Tauri; esto no equivale a compilar Windows.

No se comprobó Tablist en vivo, importación manual, audio audible, MIDI físico ni Windows en esta entrega. Tampoco se actualizó el bundle Intel, se modificó la biblioteca real ni se creó un frontend nativo. La extracción de estos trabajadores no implica que toda la aplicación o la lógica de la interfaz hayan dejado de depender de tecnología web.

## Avance anterior: trabajadores de audio personalizado y BPM

En esa etapa, `olooper_core::bpm_jobs::BpmJobs::start_catalog` abrió su propia conexión para procesar pistas fuera de Tauri, y se trasladaron la cola y el procesamiento de audio personalizado. Los trabajos SWF/EXE y Tablist seguían en Tauri; su extracción posterior se describe arriba.

Una prueba independiente en `crates/olooper-core/tests/jobs_api.rs` importa un WAV temporal a través de la cola, reabre el catálogo y ejecuta el reanálisis de BPM mediante callbacks, sin Tauri ni dispositivo de audio. En macOS x86_64 pasaron 291 pruebas unitarias y tres de integración del núcleo, y 36 de la aplicación; cuatro pruebas del núcleo quedaron ignoradas por necesitar muestras externas. No se probó Windows, reproducción audible ni una importación manual, y no se actualizó el bundle Intel.

Como preparación para los contenedores, la copia opcional de SWF/EXE se trasladó al núcleo manteniendo la validación del directorio, escritura temporal verificada y publicación sin sobrescritura; pasó la prueba existente de copias, deduplicación y colisiones. También pasó por separado una prueba nueva de cancelación de audio personalizado con informe parcial serializado.

Referencia de código: `06bec07a88466af0fca0db78af616f3e09bf043f` (0.8.1-R), macOS Darwin x86_64, Rust 1.98.1. Este inventario es inicial: no acredita pruebas manuales ni cobertura completa por plataforma.

| Flujo | Entrada / implementación | Contrato y responsabilidad | Estado |
| --- | --- | --- | --- |
| Biblioteca y pistas | `src/tauri.ts`: `library_list`, `library_init`, `library_restore`; `src-tauri/src/lib.rs`; `library/` | Catálogo y selección en Rust; preferencias de selección y presentación en React. | Inventariado; falta comprobación manual. |
| Audio y loops | `player_*` en `src/tauri.ts` y `src-tauri/src/lib.rs`; `player/` | Cargar biblioteca por ID, incluidos `embedded`; estado compartido mediante polling. | Inventariado; falta prueba audible. |
| Importación | `import_swf`, `import_exe`, `import_custom`, `import_tablist`, `import_linked_file`; trabajador `olooper-import` | Suscripción antes de encolar, cola acotada y eventos `olooper:import-progress` con informe final; conexión SQLite independiente. | Inventariado; falta prueba manual. |
| Carpetas vinculadas | `library_link_folder`, `library_rescan_folder`; `library/folders.rs` | No borrar fuentes originales; validar rutas y biblioteca activa. | Inventariado. |
| Forma de onda y BPM | `player_waveform_peaks`, `reanalyze_bpm`; `waveform.rs`, `bpm_jobs.rs` | React dibuja en Canvas; trabajos BPM emiten `olooper:bpm-reanalysis-progress` y admiten cancelación. | Inventariado. |
| MIDI | `midi_*`; `midi.rs`, `midi_map_files.rs`; `src/midi*.ts` | Dispositivos y mensajes en Rust; asignaciones y acciones en React; evento `olooper:midi-message`. | Inventariado; falta dispositivo físico. |
| Tablist | `src-tauri/src/tablist.rs`; `src/hooks/useTablist*` | Un webview oculto obtiene credenciales/respuestas del servicio; no asumir que HTTP directo es compatible. | Inventariado; proveedor sin web pendiente. |
| Escritorio | `src/tauri.ts`, `src/components/ImportBar.tsx`, menús en `src-tauri/src/lib.rs`, `drag_out.rs` | Diálogos, menús (`olooper:menu-command`), arrastrar y explorador corresponden a la interfaz de escritorio. | Inventariado; comprobar macOS y Windows. |
| Preferencias y navegación | `src/appPreferences.ts`, `src/audioOutputPreferences.ts`, `src/App.tsx` | Preferencias en `localStorage`; Random y navegación tienen lógica TypeScript que requerirá revisión al migrar. | Inventario de claves y migración pendientes. |

Mediciones de memoria, CPU, dispositivos reales y comprobaciones en Windows: **pendientes**; no se han realizado como parte de esta referencia.

## Preferencias locales identificadas

| Claves | Uso y lugar de lectura |
| --- | --- |
| `olooper.library.root` | Raíz recordada, `src/components/TopBar.tsx`. |
| `olooper.library.search`, `.source`, `.bpm`, `.duration` | Filtros, `src/hooks/useLibraryFilters.ts`. Cada nombre completo empieza por `olooper.library`. |
| `olooper.library.sort`, `.looperPaneWidth`, `.selectedGroup` | Orden y estado visual, `src/components/Sidebar.tsx`. |
| `olooper.midi.maps`, `.bindings`, `.input`, `.output` | Mapas y selección de dispositivos; `bindings` es una clave heredada. `src/midiMaps.ts`, `src/App.tsx`. |
| `olooper.audio.output`, `.output-pairs` | Dispositivo y canales recordados; `src/audioOutputPreferences.ts`, `src/components/AudioSettingsDialog.tsx`. |
| `olooper.import.copy-source` | Copia opcional de archivos fuente, `src/App.tsx`, `src/tauri.ts`. |
| `olooper.appearance.idle-cover-enabled`, `.idle-cover-delay-minutes` | Apariencia en reposo, `src/appPreferences.ts`. |

Estos datos siguen en `localStorage`; no se ha implementado su exportación o migración. Revisar todas las claves y valores por defecto antes de retirar React.

## Primer avance de implementación

- `crates/olooper-core` contiene MIDI, con el mismo formato JSON de mensajes y una función receptora Rust en vez de `AppHandle`. El adaptador de `src-tauri/src/lib.rs` conserva `olooper:midi-message`.
- `src-tauri/src/bpm_jobs.rs` todavía pertenece a la aplicación Tauri, pero publica progreso mediante una función receptora; el adaptador conserva `olooper:bpm-reanalysis-progress`.
- El núcleo tiene su propio `Cargo.lock` para pruebas independientes; la aplicación conserva `src-tauri/Cargo.lock`. Al cambiar dependencias compartidas comprobar ambos.
- El modelo `LoopBuffer` y el límite de duración del reproductor están en `olooper_core::audio` y se reexportan desde `player`; el motor de reproducción permanece en Tauri.
- El cálculo de picos de waveform, sus límites, datos serializados y cancelación cooperativa están en `olooper_core::waveform`. `src-tauri/src/waveform.rs` reexporta esa API y conserva la decodificación y la caché en disco; no se ha trasladado el flujo completo de waveform.
- Aún no se ha extraído el flujo completo biblioteca/reproductor, el trabajador de importación ni Tablist. No se ha eliminado el webview ni implementado un frontend nativo. El primer hito completo de la fase 2 sigue pendiente.

Comprobaciones automáticas en macOS 12.7.6 x86_64, Node 24.23.0, pnpm 12.9.1 y Rust 1.98.1: el núcleo pasó 10 pruebas; el frontend pasó typecheck, 348 pruebas y compilación de producción. No equivalen a reproducción audible ni pruebas con dispositivos.

La aplicación Rust pasó 296 pruebas; cuatro quedaron ignoradas porque requieren archivos de muestra. La prueba IPC incluye un catálogo temporal con WAV, análisis BPM y CUEs, y otra comprueba comandos MIDI sin dispositivo. Los doctests pasaron por separado (sin ejemplos ejecutables); dos ejecuciones concurrentes con compilaciones fallaron al resolver dependencias, por lo que conviene serializar estas comprobaciones. Se compiló la aplicación de escritorio y se comprobó que abre su ventana y muestra la versión 0.8.1-R. No se comprobó reproducción audible ni importación desde la interfaz.

Durante la comprobación, el usuario abrió su biblioteca existente para probar la aplicación. La automatización también intentó seleccionar una carpeta temporal, pero no se verificó que el cambio se aplicara; después se cerró la aplicación al detectar la biblioteca existente. No se realizaron importaciones ni eliminaciones automatizadas. Un identificador de aplicación distinto no garantiza por sí solo aislar la ruta de biblioteca.

## Avance posterior: cálculo de waveform

En macOS x86_64, la extracción del cálculo se verificó con 12 pruebas del núcleo, incluidas serialización y cancelación sin ventana, y con la suite de la aplicación: 296 aprobadas, cuatro ignoradas por fixtures y doctests correctos. Las pruebas existentes comparan los bits de los picos, los límites de cancelación, la caché y el audio incrustado. También pasaron typecheck, 348 pruebas del frontend y build de producción con Node 24.23.0. El árbol de dependencias del núcleo no contiene Tauri para esta plataforma. No se hizo otra prueba manual ni se actualizó el bundle Intel existente.

## Avance posterior: análisis de BPM

Los estimadores de BPM general y de loops, sus pruebas y el gestor de memoria compartido están en `olooper-core`. La aplicación adapta su cancelación de importación y trabajos BPM a una consulta Rust, manteniendo los puntos de comprobación y el único bloqueo de trabajo pesado compartido con decodificación e importación. Los trabajos BPM y el catálogo todavía permanecen en la aplicación.

En macOS x86_64 pasaron 29 pruebas del núcleo y 280 de la aplicación, con cuatro ignoradas por fixtures; los tests del estimador y memoria se trasladaron al núcleo, por eso cambia el recuento de la aplicación. Pasaron también los doctests, typecheck y 348 pruebas del frontend. La consulta del árbol Cargo para todos los destinos no encontró Tauri; no equivale a compilar ni probar en Windows. No se actualizó el bundle Intel ni se hizo una nueva prueba manual.

## Avance posterior: regiones de audio

Las conversiones entre milisegundos y frames, la validación de regiones y la búsqueda del cruce por cero están en `olooper_core::audio`. El reproductor utiliza las mismas funciones y conserva sus pruebas anteriores; el núcleo añade pruebas independientes de límites, validación y búsqueda sin dispositivo. El motor y la decodificación siguen en la aplicación.

En macOS x86_64 pasaron 31 pruebas del núcleo y 280 de la aplicación, con cuatro ignoradas por fixtures y doctests correctos. No se hizo otra prueba manual ni se actualizó el bundle Intel existente.

## Avance posterior: creación automática de loops

El generador de candidatos y sus tipos serializables se trasladaron a `olooper_core::autoloop`, con sus siete pruebas existentes. El adaptador de la aplicación conserva la consulta de cancelación durante la estimación BPM: como antes, una estimación cancelada se trata como ausente y el resto del análisis continúa. Una prueba adicional comprueba esa consulta y el JSON sin Tauri.

En macOS x86_64 pasaron 39 pruebas del núcleo y 273 de la aplicación, con cuatro ignoradas por fixtures y doctests correctos. Las siete pruebas trasladadas explican el cambio de recuento en la aplicación. No se hizo otra prueba manual ni se actualizó el bundle Intel existente.

## Preparación de biblioteca y trabajos

Se trasladaron a `olooper-core` el registro de audio, la operación de renombrado atómico sin sobrescritura y el descubrimiento acotado de carpetas. La aplicación reutiliza esas mismas implementaciones y el mismo estado del registro; se conservaron sus pruebas de seguridad. Son dependencias preparatorias: todavía no se han trasladado el catálogo, el motor, la cola de importación ni los trabajos BPM.

También se trasladaron la lectura acotada y el estado compartido de cancelación de importación y BPM. Los contextos siguen siendo locales al hilo, la cancelación anticipada conserva su límite y caducidad, y la aplicación y el núcleo consultan las mismas instancias. Una prueba verifica el aislamiento entre hilos y la prioridad de los errores. En macOS x86_64 pasaron 53 pruebas del núcleo y 260 de la aplicación; otras cuatro de la aplicación se ignoraron por falta de muestras. Los tests de lectura acotada pasaron al núcleo, lo que explica el cambio de recuento. Esta preparación no completa todavía ninguno de los dos flujos solicitados.

## Modelos del catálogo

`olooper_core::catalog` contiene los tipos de pista, playlist y resultado de importación; la biblioteca los reexporta para conservar el contrato existente. Las pruebas independientes verifican la serialización del informe y el orden de las referencias de una playlist. Esto no traslada las operaciones de playlist, SQLite, el reproductor ni los trabajadores.

En macOS x86_64 pasaron 55 pruebas del núcleo y 260 de la aplicación, con cuatro ignoradas por fixtures y doctests correctos. No se actualizó el bundle Intel ni se hizo una nueva prueba manual. Siguen pendientes los puntos 1 y 2 completos y, después, las operaciones restantes del punto 3; Tablist conserva su dependencia del webview para App Check.

Los tipos de alcance, informe y progreso de los trabajos BPM también están en `olooper_core::bpm_jobs`; la aplicación reutiliza esos tipos y el trabajador sigue en `src-tauri/src/bpm_jobs.rs`. Se añadieron pruebas del formato JSON y los estados finales. Pasaron 57 pruebas del núcleo y 260 de la aplicación, con cuatro ignoradas por fixtures. La variante sin campos `library` sigue aceptando campos adicionales durante la deserialización, comportamiento ya existente de Serde; no se modificó el contrato en esta extracción.

## Conversión, metrónomo y disponibilidad

La conversión de PCM a MP3 está en `olooper_core::audio_conversion`, y la generación del compás de metrónomo en `olooper_core::metronome`. La aplicación conserva las pruebas de integración que decodifican el MP3 y verifican el metrónomo; el núcleo añade pruebas independientes sin hardware. Las operaciones de conversión de archivos y el motor de audio siguen en la aplicación.

El caché acotado y de corta duración que consulta la disponibilidad de archivos se trasladó a `olooper_core::file_availability` junto a sus cuatro pruebas, manteniendo las comprobaciones reales para rutas no almacenadas. En macOS x86_64 pasaron 63 pruebas del núcleo y 256 de la aplicación; otras cuatro se ignoraron por fixtures. Los cuatro tests trasladados explican la reducción en la aplicación. Pasaron los doctests. No se actualizó el bundle Intel ni se hizo una nueva prueba manual; la migración integral de biblioteca, reproductor y trabajadores sigue pendiente.

## Coordinación de BPM y estado del reproductor

`olooper_core::bpm_jobs::BpmJobs` coordina el hilo de reanálisis, la admisión de un único trabajo, el estado, la cancelación, la limitación de eventos y la publicación terminal. Recibe una función que realiza el trabajo; el adaptador abre la biblioteca en el hilo y procesa las pistas como antes. Se mantiene el mismo contexto de cancelación y las pruebas de la aplicación sobre resultados parciales y errores. El núcleo añade pruebas independientes de admisión, cancelación, finalización y pánico. El procesamiento de pistas y SQLite aún no están en el núcleo.

El tipo serializable `PlayerStatus` y sus valores iniciales también están en el núcleo; el motor de reproducción lo reexporta. Esto no traslada el motor ni sus dispositivos. En macOS x86_64 pasaron 68 pruebas del núcleo y 255 de la aplicación; cuatro de la aplicación quedaron ignoradas por fixtures y pasaron los doctests. Una prueba de limitación de eventos se trasladó al núcleo. No se actualizó el bundle Intel ni se realizó otra prueba manual.

## Decodificación, parsers y cola de importación

La decodificación de audio y los parsers SWF/EXE se encuentran en `olooper-core`, conservando los límites de entrada y memoria y sus pruebas, incluida la prueba ignorada con una muestra real. `olooper_core::import_jobs` contiene la admisión acotada y el recorrido secuencial de la cola, con el mismo estado compartido de cancelación; el adaptador sigue siendo responsable de ejecutar cada importación, conservar informes parciales y emitir eventos. La apertura de la biblioteca y las operaciones concretas de importación aún no se han trasladado.

En macOS x86_64 pasaron 101 pruebas del núcleo y 226 de la aplicación; quedaron ignoradas una y tres respectivamente por necesitar muestras externas. Pasaron los doctests. Estas pruebas no sustituyen una prueba de reproducción audible, MIDI físico ni comprobaciones en Windows. El motor y el catálogo completos siguen en la aplicación; no se ha actualizado el bundle ni tocado la biblioteca real.

## Motor de reproducción trasladado

El motor completo, su hilo, transporte, carga y precarga, control de velocidad y tono, dispositivos, regiones de loop y pruebas están en `olooper_core::player`; la aplicación reexporta su API. La reproducción de fuentes incrustadas y su caché compartida están en `olooper_core::embedded`, y la caché persistente de formas de onda está en `olooper_core::waveform_cache`. Se conserva una sola instancia de cada caché, la verificación de hash de los contenedores y el tratamiento del seek MP3. Una prueba de integración externa al crate decodifica un WAV temporal, comprueba un loop y arranca el motor sin dispositivo ni Tauri.

En macOS x86_64 pasaron 172 pruebas unitarias del núcleo y una prueba de integración, además de 155 pruebas de la aplicación. Se ignoraron dos pruebas de cada suite por muestras externas; los doctests pasaron. El árbol de dependencias del núcleo para todos los targets no contiene Tauri. No se ha comprobado reproducción audible, hardware ni Windows, y el bundle Intel no se ha actualizado.

## Biblioteca trasladada

`olooper_core::library` contiene el catálogo SQLite, migraciones, carpetas vinculadas, playlists, importación de archivos y contenedores, BPM por pista, Serato, conversión, exportación y recuperación de operaciones. `src-tauri/src/library/mod.rs` reexporta sus tipos y funciones para los comandos existentes. Los cálculos de BPM de la biblioteca siguen usando el contexto de cancelación compartido. Las pruebas de migración, persistencia, recuperación, fuentes incrustadas y seguridad se trasladaron con el código.

Una prueba de integración pública importa un WAV temporal, cierra y reabre la biblioteca, prepara su carga y lo decodifica sin Tauri ni dispositivo, comprobando que el archivo original permanece intacto. En macOS x86_64 pasaron 291 pruebas unitarias del núcleo, dos de integración y 36 de la aplicación; cuatro del núcleo quedaron ignoradas por necesitar muestras externas. Pasaron los doctests y `git diff --check`. El árbol de dependencias del núcleo para todos los targets no contiene Tauri, lo que no equivale a compilar o probar Windows. No se ha actualizado el bundle ni realizado una nueva prueba audible. Los adaptadores de trabajos de importación y BPM y Tablist siguen en la aplicación.
