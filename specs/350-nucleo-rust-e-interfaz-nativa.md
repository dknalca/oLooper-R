# oLooper-R: núcleo Rust independiente y transición a una interfaz nativa

> **Nota de lectura:** este documento conserva el plan y las decisiones de
> transición como registro histórico; las tablas y estados de cada etapa no son
> necesariamente vigentes. La aplicación actual usa Slint, `olooper-core` y un
> auxiliar Wry para Tablist; React y Tauri se retiraron. Tablist aún requiere un
> webview para App Check. Consulta [la documentación actual](../docs/README.md)
> y [sus limitaciones](../docs/prototipo-slint.md).

**Estado:** migración en curso sobre `0.8.1-R`; el núcleo, la biblioteca, el motor y los trabajadores principales ya se han separado, pero los criterios de salida y la interfaz nativa siguen pendientes. Ver `docs/referencia-migracion-rust.md` para resultados y límites. **Objetivo:** que la versión de escritorio para macOS y Windows pueda funcionar sin React, Tauri ni webview, conservando el comportamiento y las bibliotecas de los usuarios.

El prototipo ofrece preferencias de pantalla independientes del catálogo: portada ampliada tras 60 segundos por defecto, con duración configurable o desactivación, y altura de la onda configurable u oculta. Deben persistir al reiniciar, validar sus límites y conservar el acceso a título, BPM y Pitch cuando se oculta la onda.

La forma de onda oculta no dibuja marcadores CUE. El clic directo y el menú
contextual usan la misma posición acotada; si cambia la pista activa, el menú
anterior no puede buscar, guardar un CUE ni exportar audio.

El ajuste manual de BPM debe ofrecer una sugerencia calculada para el audio completo como loop cerrado 4/4, sin guardar automáticamente, y permitir corregir la octava mediante ×2 y ÷2. El guardado explícito usa el catálogo de la biblioteca seleccionada; las respuestas tardías de análisis de otra biblioteca o pista no deben aplicarse al diálogo actual.

Al eliminar un looper de Tablist, tras confirmación se eliminan sus archivos gestionados y su catálogo; nunca se eliminan fuentes originales externas. La pantalla de audio distingue la frecuencia del flujo abierto y el búfer solicitado de un tamaño predeterminado que el backend no puede consultar. Los atajos no deben impedir editar texto, y el transporte debe conservarse accesible desde Tablist.

## Arquitectura

| Pieza | Responsabilidad |
| --- | --- |
| `olooper-core` (biblioteca Rust propuesta) | Catálogo, motor de audio, lectura de pistas por ID, importación, análisis, forma de onda y acceso MIDI. Expone operaciones, resultados y notificaciones Rust. Se construye y prueba sin Tauri, Node ni una ventana. |
| `src-tauri/` + React (temporales) | Los comandos actuales traducen argumentos y resultados; el adaptador reenvía eventos del núcleo. React conserva sus pantallas, `src/tauri.ts` y el comportamiento actual mientras dure la transición. |
| Aplicación nativa | Enlaza el mismo núcleo en el mismo proceso. Se ocupa de ventanas, dibujo, menús, diálogos, teclado, arrastrar archivos e integración con el escritorio. |

Cada aplicación crea una instancia del núcleo: un motor de audio, una biblioteca seleccionada y sus trabajadores. No se propone un servidor HTTP, un proceso auxiliar ni un protocolo nuevo. Durante la transición se podrá iniciar **uno u otro ejecutable** para probarlos; no hace falta que ambos controlen la misma sesión de audio. La API será independiente de la interfaz, sin prometer una ABI para otros lenguajes antes de necesitarla.

## Fases y criterios de salida

1. **Fijar la referencia actual.** Inventariar los comandos, eventos y capacidades por flujo de usuario a partir de `src-tauri/src/lib.rs`, `src/tauri.ts` y `src/components/ImportBar.tsx` (drag-and-drop directo del webview). Registrar qué preferencias viven en `localStorage` y qué decisiones residen en TypeScript, en particular Random y las asignaciones MIDI. Ejecutar los tests actuales. Medir memoria en reposo y durante reproducción con la forma de onda visible, usando una compilación de distribución y una biblioteca de prueba reproducible; incluir los procesos del webview. **Salida:** matriz de funciones por plataforma y medición de referencia.
2. **Extraer un primer flujo completo manteniendo React.** Crear `crates/olooper-core/` y referenciarlo como dependencia local desde `src-tauri/Cargo.toml`. Empezar por abrir una biblioteca de prueba, listar pistas, cargar por ID y reproducir/pausar. Mover las implementaciones existentes y sus pruebas por grupos de dependencias, sin duplicarlas. Los comandos Tauri delegan al núcleo conservando nombres, argumentos, respuestas y errores que espera React. **Salida:** se puede probar el flujo vía Rust sin iniciar Tauri, y usarlo desde React como hasta ahora.
3. **Completar la separación.** Mover por entregas importación y trabajos BPM, waveform, MIDI, Tablist y las operaciones restantes del catálogo y reproductor. Sustituir `AppHandle` y emisiones directas por notificaciones Rust; pasar rutas del sistema como parámetros cuando proceda. El núcleo gestiona cola, cancelación, cambio de biblioteca y cierre de trabajadores; los adaptadores evitan bloquear el hilo de interfaz. Conservar los nombres de eventos Tauri y sus cargas útiles, incluidos `report` y `custom_report`: el cliente se suscribe antes de encolar y distingue admisión de finalización. Los menús, la apertura del explorador y el inicio de un arrastre quedan en el escritorio; el núcleo decide qué pistas se pueden exportar. **Salida:** el árbol de dependencias de `olooper-core` no incluye Tauri y sus pruebas cubren trabajos rápidos, cancelación, errores y cambio de biblioteca. Pasan también los tests IPC y los de React.
4. **Validar una interfaz nativa pequeña en ambos sistemas.** Primer candidato: **Slint** con Rust, para mantener una sola interfaz sin webview. Crear un ejecutable que enlace solo el núcleo y muestre biblioteca, reproducción, forma de onda y búsqueda de posición. Probar teclado, escalado, fluidez durante reproducción y viabilidad del arrastre nativo donde hoy esté soportado. Repetir las mediciones de la fase 1 en el mismo equipo y con los mismos datos, incluyendo memoria total y CPU. **Salida:** demo ejecutable en macOS y Windows y decisión documentada sobre el toolkit basada en medidas y pruebas. Si no encaja, se conserva el núcleo y se cambia únicamente el prototipo.
5. **Migrar la interfaz por flujos.** Primero navegación, búsqueda y playlists; luego importación y sus informes; después CUEs, loops, BPM, Random, salidas de audio, MIDI, preferencias y acciones del escritorio. Para cada flujo, usar la versión React como referencia. Las reglas compartidas (por ejemplo, cuándo programar el siguiente cambio Random) pueden pasar a Rust con los casos de prueba de TypeScript como referencia; foco, selección visual y dibujo pertenecen a la interfaz. Antes del corte, definir cómo recuperar las preferencias necesarias de `localStorage` y probar la actualización desde `0.8.1-R` sobre una copia de datos reales. **Salida:** paridad verificada por plataforma, incluidas las limitaciones preexistentes.
6. **Cambiar la distribución y retirar la capa web.** Empaquetar primero la aplicación nativa de prueba en macOS y Windows. Comprobar instalación, inicio, reapertura de la biblioteca y funcionamiento de audio/MIDI con dispositivos reales, distinguiendo estas pruebas de las de compilación. Conservar una versión React recuperable hasta validar el cambio. Solo entonces retirar frontend web, adaptador Tauri y pasos de Node/Vite de la distribución; actualizar CI e instrucciones de compilación. **Salida:** los paquetes finales arrancan y funcionan sin webview y el usuario conserva catálogo, audio y ajustes migrados.

### Prototipo Slint

El contador Random muestra el tiempo al final de bucle elegido, mientras Práctica mantiene su contador independiente en la esquina superior derecha. Para comprobar la paridad de edición, los CUE se dibujan en la forma de onda a partir de los metadatos Serato, y la conversión contextual del WAV administrado reutiliza el servicio del núcleo.

Las opciones de Pantalla, Audio, MIDI y Atajos comparten una ventana de
Preferencias con pestañas; los accesos del menú abren la pestaña correspondiente.
Al aplicar o actualizar los dispositivos, los selectores de Audio y MIDI
muestran la salida aplicada, o indican que la salida guardada no está disponible.
La búsqueda local mantiene un índice de textos e identificadores por catálogo
para evitar normalizar todas las pistas en cada consulta.

`crates/olooper-slint/` usa directamente el núcleo Rust para el catálogo local y la reproducción. Abre o crea una biblioteca y pregunta por extracción y copia de SWF/EXE, también para carpetas; importa audio personalizado mediante el flujo administrado. La tabla prepara las filas visibles y permite reproducir desde la pista seleccionada. El trabajo de onda (4096 intervalos), portadas e importaciones se ejecuta fuera del hilo de transporte. La interfaz incluye menús, preferencias de audio y MIDI, CUEs de audio administrado, temporizador de práctica y portada ampliada. Son funciones preliminares, sin validación física de MIDI o ruteo. Para Tablist, la importación se ejecuta en el proceso propietario de la biblioteca y un proceso auxiliar conserva el proveedor Tauri con webview para App Check, sin abrir el catálogo. La paridad completa sigue pendiente; ver `docs/prototipo-slint.md`. Abrir la biblioteca usa `Library::open`, que puede aplicar migraciones, activar WAL y recuperar archivos; usar una copia de prueba y no abrirla simultáneamente con la app principal.

La barra de posición y la onda comparten un reloj visual interpolado. El motor sigue siendo la referencia en pausas y saltos; la extrapolación se limita si el audio no avanza. La preparación inicial del catálogo se ejecuta en segundo plano antes de cambiar de biblioteca. Las pruebas de interfaz verifican el centro del botón de cada fila, su acción y que Espacio no controle el audio mientras se escribe en la búsqueda.

El reloj del transporte alterna al pulsarlo entre posición/duración y tiempo
restante de pista. El restante se limita a cero y se calcula en tiempo de pista,
sin estimar velocidad de reproducción ni repetición de bucle.

El reproductor muestra el BPM original y el efectivo (original multiplicado
por la velocidad) y abre el diálogo de edición al pulsarlos. La pista activa
se puede editar aunque el filtro actual la oculte; se conserva como destino la
biblioteca abierta y la identidad de la pista, no la fila visible.

Esta prueba no decide aún la tecnología definitiva: faltan pruebas manuales de audio e interfaz, Windows, accesibilidad, rendimiento, integración de escritorio y revisión de licencias de Slint para la distribución elegida.

### Plan para pasar de prototipo a beta de uso diario

Revisión estática del 5 de diciembre de 2026. La v16 es el último paquete Intel; los cambios posteriores de cabecera, MIDI, Pitch y Random están en el código y aún no están validados en un paquete. Las siguientes son entregas propuestas, no resultados medidos.

Avance posterior: las modificaciones de favoritos actualizan únicamente las filas afectadas cuando no cambian los resultados del filtro; la región de práctica y el orden de pistas de playlist se guardan en la biblioteca. La importación admite cancelación cooperativa y conserva los resultados confirmados; el escaneo de carpetas comprueba la cancelación entre entradas sin importar un listado parcial. Se separaron la cabecera y las filas principales y avanzadas del transporte en componentes; los controles se distribuyeron en filas. Un recorrido local automatizado pasó con red bloqueada y sin el auxiliar de Tablist; no sustituye una sesión gráfica. Hay pruebas automatizadas de persistencia y cancelación parcial, y del botón Aplicar con Random personalizado seleccionado programáticamente, pero todavía faltan el recorrido gráfico completo, la selección mediante el desplegable, la medición de CPU/memoria y la verificación con dispositivos y Windows. La cancelación no interrumpe inmediatamente una descarga de red ni una operación de sistema en curso. La medición real comparativa sigue pendiente.

1. **Fijar una referencia de uso real (P0).** Comparar la v16 y la siguiente candidata en el mismo Mac Intel con una biblioteca temporal: abrir, buscar, reproducir desde la fila, saltar en la onda, fijar un CUE y cambiar por Random durante una importación. Incluir WAV administrado, pista incrustada, título largo y biblioteca vacía. Registrar latencia clic→respuesta visual y clic→primer avance del motor por separado, tiempos de cuadro p50/p95, CPU en pausa y memoria antes y después de repetir el recorrido. Separar carga en frío de caché caliente y anotar renderizador. El tiempo de filtrado sintético publicado no mide ese recorrido.
2. **Cerrar el diseño y la interacción (P0).** Extraer primero cabecera y transporte de `ui/app.slint` con sus callbacks actuales; definir una altura y alineación compartidas para botones, iconos y selectores. Priorizar reproducción, onda y CUE; mantener accesibles los controles secundarios en ventana estrecha. Verificar a 880×560 y en ventana amplia, con cuatro CUE, Random personalizado y títulos largos. Criterio: sin solapamientos, etiquetas legibles, selección visible, foco de teclado predecible y acciones de icono con nombre accesible. Complementar pruebas de renderizado con inspección en macOS.
3. **Eliminar el coste dominante medido (P1).** `ListView` virtualiza el dibujo, pero `visible_labels` construye una fila por **cada resultado** y `Update::Tracks` sustituye el modelo completo. Medir una búsqueda amplia y marcar una favorita con 10.000 y 100.000 pistas. Si domina la reconstrucción, actualizar la fila por ID o eliminarla de Favoritas sin reconstruir todas; conservar orden de playlists y selección. Medir aparte los despertares del temporizador de 16 ms en pausa. Aceptar cada optimización solo si mejora su métrica respecto a la referencia sin empeorar el transporte ni introducir saltos en la onda.
4. **Completar una sesión de práctica de principio a fin (P1).** Priorizar guardar la región de práctica, reordenar una playlist y cancelar una importación con informe parcial. Reutilizar el núcleo y contrastar el comportamiento con React. Criterio: tras reabrir la biblioteca se conservan orden y región; cancelar mantiene las pistas ya confirmadas y permite seguir reproduciendo. El audio incrustado no genera archivos de audio ni admite escrituras Serato. Separar en módulos de Rust los flujos que se modifiquen, sin reescribir todo `main.rs` a la vez.
5. **Calificar la beta y decidir Tablist (P2).** Probar que una sesión local completa funciona sin red ni auxiliar. En prueba separada probar catálogo, fallo de red y recuperación sin interrumpir el audio. El proveedor actual requiere Tauri y webview: sustituirlo solo con una vía compatible con la autorización del servicio, o mantenerlo como dependencia explícita de esa función. Verificar con hardware la reconexión MIDI, los canales L/R y la transición audible de Random; registrar Windows y revisión de licencia antes de declarar distribución multiplataforma. Las pruebas pendientes no bloquean la beta local Intel si se identifica ese alcance.

## Guía de ejecución: fases 1–3

Ejecutar los comandos desde la raíz de `oLooper-R`. Los archivos bajo `src-tauri/` y `src/` que se citan como referencia ya existen; `crates/olooper-core/` se creará en la fase 2. Un **adaptador** es la pieza que traduce entre React/Tauri y Rust. Por ejemplo, recibe un `id` de JavaScript y devuelve un resultado serializado; no decide cómo localizar o decodificar el audio.

### Fase 1 · Saber qué hay que conservar

**1. Preparar una referencia repetible.** Anotar el commit (`git rev-parse HEAD`), sistema, arquitectura, versiones de Rust, Node y pnpm. Usar Node 24, pnpm 12.9.1 y Rust compatible con el mínimo 1.89. Instalar los prerrequisitos de escritorio del README para el sistema de prueba. En una copia limpia, ejecutar:

```sh
pnpm install --frozen-lockfile
pnpm run typecheck
pnpm test
pnpm run build
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

Registrar resultado, fallos y pruebas ignoradas. Si falla la preparación, resolverla antes de mover módulos; si ya falla una prueba en el commit de referencia, documentarla y repetir esa misma prueba al comparar. Para recorrer las pantallas, `pnpm tauri dev` inicia la aplicación completa; `pnpm run dev` por sí solo solo inicia Vite.

**2. Elaborar una tabla por acción del usuario.** Crear durante esta fase `docs/referencia-migracion-rust.md`. Para encontrar las conexiones, empezar en `src/tauri.ts`, buscar el nombre de `invoke` en `src-tauri/src/lib.rs` y seguir la llamada hasta su implementación. Hacer también el recorrido inverso desde `generate_handler!`: hay comandos que no están en el archivo principal. Para descubrir dependencias menos visibles:

```sh
git grep -n -E 'tauri::|tauri_plugin_' -- src-tauri/src
git grep -n -E '@tauri-apps|localStorage|olooper:' -- src
```

Ejemplo de dos filas; completar la tabla para los demás flujos e indicar plataforma, prueba y estado («probado», «pendiente» o «no soportado actualmente»).

| Acción | Entrada y salida actuales | Quién debe decidir | Qué observar |
| --- | --- | --- | --- |
| Ver biblioteca | `libraryList()` → `library_list` → `Track[]` | Rust lista; React presenta | Biblioteca vacía devuelve `[]`; tras importar, reaparece el mismo ID al reabrir. |
| Cargar pista | `player_load_library_track` recibe `id` y `atLoopEnd`; devuelve `PlayerStatus` | Rust resuelve el ID y el momento del cambio | Probar pista gestionada y `embedded`; un ID inexistente devuelve error. |

Incluir reproducción, waveform, CUE/loops, Random, importación local/Tablist, carpetas vinculadas, BPM, MIDI, preferencias y acciones del sistema. Para cada evento registrar nombre literal, quién lo publica, quién se suscribe y cuándo deja de escuchar. Para cada preferencia registrar clave, valor por defecto y lugar de lectura/escritura: las pruebas en `src/appPreferences.test.ts` y `src/audioOutputPreferences.test.ts` dan ejemplos. En esta fase solo se inventaría; no se cambia el almacenamiento.

**3. Preparar datos y medir.** Crear una biblioteca desechable desde la app. Importar un WAV corto; si se dispone de un SWF/EXE de prueba autorizado, importarlo también en modo de audio incrustado. Anotar tipo, duración e ID de las pistas, número de entradas, dispositivo de salida y estado de caché. Conservar la biblioteca y las fuentes para repetir la sesión. No subir a Git ni la biblioteca ni muestras reales.

Para medir, usar una compilación de distribución (`./scripts/build.sh --native` en macOS o `.\scripts\build.ps1` en Windows), cerrar la sesión de desarrollo y abrir solo la compilación medida. Un protocolo sencillo: abrir la biblioteca, esperar 30 s sin reproducir, tomar una muestra, reproducir el WAV en bucle con waveform visible, tomar otra a los 30 s y repetir tres veces. Registrar memoria y CPU del proceso de la app **y** de los auxiliares del webview atribuibles a ella. Usar Monitor de Actividad en macOS o Administrador de tareas en Windows; anotar columna, unidad y procesos incluidos. Si un auxiliar no se puede atribuir, indicarlo. Comparar después dentro del mismo sistema con idéntica herramienta y protocolo: la suma de memorias residentes puede contar páginas compartidas más de una vez.

**Entrega revisable:** tabla de flujos, resultados de pruebas y tabla `SO | commit | escenario | procesos | memoria | CPU | observaciones`. Otro desarrollador debe poder repetir las dos mediciones. Una plataforma sin medir queda pendiente, no validada.

### Fase 2 · Un recorrido completo sin sustituir React

**2.1. Crear la biblioteca Rust.** Hacer primero un cambio pequeño de compilación. Crear una biblioteca (en Cargo, un *crate*) y ajustar su manifiesto a edición 2021 y `rust-version = "1.89"`, como la app:

```sh
cargo new --lib --edition 2021 --vcs none crates/olooper-core
```

En `[dependencies]` de `src-tauri/Cargo.toml`, añadir `olooper-core = { path = "../crates/olooper-core" }`. En código se importa como `olooper_core`. La dependencia va **de la app al núcleo**. Mantener el manifiesto de la app y su ruta de lockfile para que sigan funcionando los scripts actuales. Actualizar `src-tauri/Cargo.lock` con `cargo check --manifest-path src-tauri/Cargo.toml`; revisar el diff, sin aprovechar la extracción para actualizar dependencias. El `--locked` de los checks posteriores de la app se usa después de este paso.

**2.2. Mover código que ya funciona.** Empezar por las utilidades que necesitan los módulos escogidos, luego por el grupo `player`/`library`. Antes de mover un módulo, buscar sus referencias `crate::` y sus pruebas. Por ejemplo, `Library::playback_request` construye tipos de `player` y `player` usa `library` para decodificar audio incrustado: moverlos al mismo crate, no convertirlos en dos paquetes que se necesiten mutuamente. Conservar en el núcleo las funciones auxiliares que ese grupo ya usa (lecturas acotadas, presupuestos de memoria, parsers, waveform); no copiar sus cuerpos en los dos sitios. Mover también los ficheros que se incluyen con `mod`, `#[path]` o `include_*`.

Compilar el núcleo después de cada grupo. Si aparece `unresolved import`, localizar primero dónde está definido el símbolo. Si es un tipo de dominio como `BpmScope`, mover el tipo y hacer que el adaptador lo reutilice. Si es un servicio como `check_cancelled`, separar el estado/consulta Rust del envío de eventos antes de mover el llamador. No anular la comprobación para hacer que compile. Si un ejemplo o un comando todavía importa `olooper::player`, una reexportación temporal desde la app permite conservar esa ruta sin duplicar implementación.

**2.3. Conectar los comandos existentes.** Seguir esta secuencia y delegar en las operaciones Rust que ya existen:

| Paso | Operación que debe ofrecer el núcleo | Qué conserva el adaptador |
| --- | --- | --- |
| Abrir/restaurar | Abrir la ruta, aplicar `LibrarySelection` y activar la biblioteca con su log. Al cambiar, descargar la pista y cancelar el BPM de la raíz anterior. La selección más reciente gana aunque acabe antes. | Resolver rutas propias del escritorio; conservar la diferencia entre `library_init` y `library_restore` cuando no existe la ruta. |
| Listar | Leer el catálogo de la biblioteca seleccionada. Distinguir «sin biblioteca» de «biblioteca vacía». | `library_list` devuelve el mismo JSON que antes, sin cambiar `src/tauri.ts`. |
| Cargar | Resolver `Library::playback_request(id)` y entregar la solicitud a `EngineClient::load_request` conservando `at_loop_end` y su valor por defecto. | `player_load_library_track` sigue aceptando `atLoopEnd`; no pasar una ruta de archivo para sustituir al ID. |
| Reproducir/pausar | Reutilizar `EngineClient` y su estado. | `player_play`, `player_pause` y `player_status` usan la misma instancia creada al arrancar. |

Los comandos que aún no se han migrado deben seguir usando el **mismo** catálogo y motor. No abrir una segunda sesión para mantenerlos funcionando. Conservar los límites de bloqueo y la ejecución fuera del hilo de interfaz en los mismos puntos; cambiar a la vez la concurrencia y la ubicación del código dificulta detectar regresiones.

**2.4. Demostrarlo por dos entradas.**

1. **Rust sin ventana:** escribir una prueba del núcleo con `tempfile::tempdir()`. El test `src-tauri/src/ipc_tests.rs` muestra cómo construir un WAV mínimo, importarlo y obtener el ID real. Abrir la biblioteca temporal, listar, comprobar ese ID, resolver la carga y probar el error de ID inexistente. Para confirmar reproducción audible, usar una salida real y un ejemplo del núcleo que reciba raíz e ID, cargue, reproduzca y pause. `src-tauri/examples/play_check.rs` sirve de referencia, pero carga por **ruta** y por sí solo no valida este hito.
2. **React:** en `pnpm tauri dev`, abrir la biblioteca de la fase 1, reproducir y pausar la misma pista. Comprobar también cambio de biblioteca y carga de una pista `embedded` si se dispone del fixture. Mantener el test IPC con ventana simulada en el adaptador: comprueba la serialización que el test Rust directo no ve.

```sh
cargo test --manifest-path crates/olooper-core/Cargo.toml
cargo test --locked --manifest-path src-tauri/Cargo.toml
pnpm run typecheck
pnpm test
```

**Entrega revisable:** ambos caminos usan el mismo código; se puede ejecutar el primer comando sin iniciar Vite, Tauri ni un dispositivo de audio para las pruebas automatizadas. Registrar aparte la prueba audible y los casos no ejecutados. No iniciar el prototipo nativo para demostrar este hito.

### Fase 3 · Retirar las dependencias restantes, una entrega a la vez

Para cada fila: (1) identificar entrada, salida, evento y prueba de referencia; (2) mover la decisión o trabajo al núcleo; (3) delegar desde el comando original; (4) ejecutar los cuatro checks de 2.4 y marcar la fila en el inventario. Si una fila falla, corregirla antes de empezar otra; React debe continuar operativo después de cada entrega.

| Entrega | Instrucción concreta | Prueba de aceptación |
| --- | --- | --- |
| Importación y carpetas vinculadas | En `src-tauri/src/lib.rs`, seguir `ImportQueue` → `import_worker_loop` → `run_*_job`. Mover cola, admisión, ejecución y cancelación al núcleo. Entregar el progreso a una función receptora Rust en vez de pasar `AppHandle`. Tauri convierte cada notificación al evento `olooper:import-progress`. Conservar conexión SQLite propia del trabajador, límites de cola y raíz capturada para cada trabajo. | Probar éxito rápido, error con informe parcial, cancelación antes y durante el trabajo y cambio de biblioteca durante la importación. La respuesta al encolado solo confirma admisión; la UI recibe un único final para el ID correcto, con `report` o `custom_report`. Referencias: `src/importJobError.test.ts`, `src/hooks/useImportJobs.test.tsx`. |
| BPM y waveform | Separar el cálculo y el estado de `src-tauri/src/bpm_jobs.rs` de `emit`. Dejar `olooper:bpm-reanalysis-progress` en el adaptador. Mantener comprobaciones de cancelación, cachés y el descarte de resultados obsoletos al cambiar de pista o biblioteca. React sigue dibujando en Canvas. | Cancelar un lote y abrir otra biblioteca; el progreso viejo no modifica el catálogo activo. Cambiar rápidamente de pista: termina mostrándose la onda de la última. Comparar con las specs 330 y 340. |
| MIDI y archivos de mapas | En `src-tauri/src/midi.rs`, reemplazar la emisión directa por una notificación; el adaptador emite `olooper:midi-message`. En `src-tauri/src/midi_map_files.rs`, mantener los diálogos en Tauri; separar la lectura/escritura por ruta cuando haga falta. Las asignaciones actuales de React siguen activas. | Probar conversión de mensaje con datos de prueba sin hardware. Comprobar aparte conexión, recepción y desconexión con dispositivo real y que cancelar un diálogo no cambie el mapa. |
| Tablist | `src-tauri/src/tablist.rs` usa **otro webview**, incluso si se sustituye la ventana React. Separar validación, parseo y preparación de la importación del mecanismo que obtiene las respuestas. El núcleo recibe resultados/datos de un proveedor; durante la transición el adaptador puede seguir usando la implementación actual. | Probar resultados de catálogo, respuesta vacía, error y cancelación con un proveedor simulado, sin red ni ventana. Verificar por separado el proveedor actual. Antes de retirar Tauri hará falta una vía nativa admitida por el servicio; si no existe, acordar cómo conservar la función. Aislar el proveedor no resuelve ese requisito. |
| Resto de biblioteca, reproductor y escritorio | Recorrer las filas aún abiertas del inventario: playlists, Serato, exportación, conversión, metrónomo, salidas, etc. La elegibilidad de un arrastre se decide en Rust; iniciar el arrastre, abrir el explorador, mostrar diálogos o enviar `olooper:menu-command` corresponde al escritorio. Comprobar que al cerrar la app se cancelan o terminan los trabajos y se liberan motor y dispositivos. | Ejecutar pruebas de catálogo y etiquetas, polling y operaciones de disco. Reabrir una biblioteca anterior, verificar CUEs y playlists y comprobar que eliminar una entrada no borra el original. Comparar la matriz con la fase 1. |

**Cómo comprobar la frontera al cerrar la fase:**

```sh
cargo tree --manifest-path crates/olooper-core/Cargo.toml
cargo check --locked --all-targets --manifest-path src-tauri/Cargo.toml
git grep -n -E 'tauri::|tauri_plugin_|AppHandle|WebviewWindow' -- crates/olooper-core
```

El árbol del **núcleo** no debe contener `tauri`, `tauri-build` ni plugins de Tauri (revisar también las dependencias para macOS y Windows). El último comando busca referencias en archivos bajo control de Git: sin coincidencias sale con código 1, que aquí es el resultado esperado. Sí habrá referencias en `src-tauri/`: esa es la ubicación correcta. Cerrar la fase cuando también pasen los checks de 2.4 y cada flujo del inventario tenga un responsable y un resultado registrado. Si falta hardware o una plataforma, dejar explícita la validación pendiente.

## Invariantes de datos y reproducción

- La extracción no requiere cambiar el esquema SQLite ni mover archivos de la biblioteca. Mantener WAL, el tiempo de espera de SQLite y la conexión separada de importación.
- Probar pistas gestionadas y pistas `embedded` de SWF/EXE. Estas últimas siguen reproduciéndose por ID sin extraer audio ni ejecutar el contenedor. Mantener las restricciones de conversión, CUE y arrastre.
- Conservar la escritura validada de etiquetas Serato, los loops guardados y la protección de archivos fuente externos.
- Mantener la cancelación de waveform y la consulta compartida de estado del reproductor; una segunda interfaz no debe multiplicar decodificaciones ni consultas por cada control.

**Primera entrega de implementación propuesta:** fases 1 y 2, sin rediseñar pantallas ni elegir todavía el toolkit definitivo. Es el primer punto en el que se puede demostrar la independencia del backend sin dejar de usar la aplicación actual.
# Experimento del auxiliar Wry

Se preparó `crates/olooper-tablist-wry` como alternativa al auxiliar Tauri de Tablist, conservando el webview para App Check y compartiendo las validaciones de red. El filtro original bloqueaba también iframes de reCAPTCHA; tras permitir sus rutas oficiales y mantener la validación del origen principal, en macOS Intel se resolvió un looper real y se importaron sus ocho pistas mediante Slint en una biblioteca temporal. Una prueba previa de descarga falló y la repetición pasó; no se ha identificado la causa del fallo intermitente. La integración usa el mismo protocolo, pero todavía no se ha sustituido el auxiliar en las aplicaciones existentes. Quedan comprobaciones de foco, cancelación en red y Windows; no eludir App Check.

### Plan de integración Slint–núcleo

1. Garantizar que la apertura y la importación notifiquen un resultado terminal también si su hilo falla inesperadamente; liberar el estado de operación para permitir reintentar sin ocultar el error. Conservar la limpieza del contexto de cancelación.
2. Verificar los recorridos con bibliotecas temporales, incluidos errores y resultados parciales, y mantener los contratos y la exclusión de operaciones simultáneas.
3. Medir antes de cambiar la persistencia síncrona de práctica o el refresco del catálogo: cualquier traslado a otro hilo debe preservar orden, lectura tras cambio de pista y vaciado al cerrar.
4. Completar por separado las pruebas interactivas de audio, MIDI, foco y Windows; no presentar resultados automatizados como validación física.

Medición inicial y cambio aplicado: el índice de catálogo tras importación o
conversión se prepara en el hilo de la operación. Las filas siguen calculándose
en transporte. El guardado de práctica se midió sin contención y permanece
sincrónico para conservar el orden; falta medirlo bajo carga real antes de
decidir una cola con garantías de vaciado. Cifras y comandos reproducibles en
`docs/prototipo-slint.md`. Las pruebas interactivas y con dispositivos siguen
pendientes.

La interfaz MIDI admite hasta dos mensajes por acción de una misma entrada, para controles equivalentes de dos decks. Las preferencias existentes siguen siendo legibles; los mapas portables con dos mensajes utilizan versión 2, que los importadores antiguos pueden rechazar. Está pendiente la prueba con un controlador físico y no se admiten dos entradas MIDI simultáneas.

## Nota de la versión 0.9.0: detección de BPM

El estimador para loops 4/4 sigue usando la duración para proponer BPM. Suaviza los ataques vecinos, reduce el peso de correlaciones calculadas con menos de dos períodos de solapamiento y prioriza el pulso directo ante evidencias indirectas a mitad o doble tempo. Esto tolera pequeñas variaciones de ejecución y reduce el peso de coincidencias aisladas. Las pruebas sintéticas no sustituyen una comprobación con los loops que produjeron errores.
