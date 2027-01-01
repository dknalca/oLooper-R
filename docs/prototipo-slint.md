# Prototipo de interfaz Slint

Esta interfaz experimental usa `olooper-core` directamente. La biblioteca local y el reproductor funcionan sin React ni webview. Tablist usa el auxiliar Wry y un webview oculto para acceder al servicio mediante App Check.

Las referencias a React o Tauri en los registros históricos del proyecto describen la aplicación anterior, cuyo código fue retirado. Los paquetes ya generados no se han modificado.

Desde la raíz del proyecto:

```sh
cargo build --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml
cargo build --locked --manifest-path crates/olooper-slint/Cargo.toml
cp crates/olooper-tablist-wry/target/debug/olooper-tablist-wry crates/olooper-slint/target/debug/oLooper-Tablist
cargo run --locked --manifest-path crates/olooper-slint/Cargo.toml
cargo test --locked --manifest-path crates/olooper-slint/Cargo.toml
```

La primera compilación descarga y compila dependencias y puede tardar varios minutos. «Biblioteca…» abre una carpeta que ya contenga `olooper.db`. «Crear…» exige una carpeta vacía y confirmación explícita. **Usa una copia de prueba** y cierra la aplicación habitual antes de abrirla. Abrir la biblioteca puede activar WAL, ejecutar migraciones y recuperar archivos pendientes; importar escribe audio y registros en esa biblioteca.

El bundle de prueba para Mac Intel incluye el auxiliar `oLooper-Tablist` junto a la interfaz Slint. No está firmado ni notarizado y Git lo ignora. En Windows, el auxiliar debe llamarse `oLooper-Tablist.exe`.

### Experimento Wry para Tablist

`crates/olooper-tablist-wry` es el auxiliar sin dependencia de Tauri. El código de validación, consultas y descargas vive en su propio directorio `src/`; Wry proporciona el webview oculto y no elimina la necesidad de App Check.

En macOS Intel se identificó que el filtro de navegación también se aplicaba a los iframes y bloqueaba reCAPTCHA. Se permiten sus rutas HTTPS específicas en los dominios oficiales, manteniendo la comprobación separada del origen de la página principal. Después, Wry resolvió un looper real mediante App Check y la prueba de Slint importó sus ocho pistas en una biblioteca temporal ya abierta en el mismo proceso. Una ejecución anterior resolvió el looper pero falló en las descargas; al repetirla pasó, sin que se haya determinado la causa del fallo. No se ha eludido App Check ni se garantiza la disponibilidad del servicio.

La integración se probó pasando el ejecutable Wry mediante `OLOOPER_TABLIST_TEST_HELPER` a la prueba ignorada de red; esa variable solo existe para pruebas. Para una distribución hay que instalar el ejecutable Wry junto a Slint con el nombre `oLooper-Tablist` (`oLooper-Tablist.exe` en Windows). La versión 0.9.0 para Mac Intel incluye este auxiliar. Quedan por comprobar el foco durante una descarga interactiva, la cancelación en red y Windows.

El auxiliar rechaza un destino inicial fuera de Tablist antes de abrir el webview y convierte un pánico del trabajador en un error, para no dejar esperando indefinidamente el bucle de la ventana. Las pruebas del protocolo comprueban que las solicitudes inválidas sin webview devuelven errores estructurados. Una segunda ejecución de la importación real con Wry también pasó en una biblioteca temporal; esto no garantiza que las descargas futuras ni el comportamiento de foco funcionen siempre.

La ventana MIDI permite aprender hasta dos mensajes distintos por acción para la entrada conectada; ambos activan el mismo comando. Borrar elimina los dos. Los ajustes existentes de un mensaje siguen siendo legibles; los mapas exportados con dos mensajes usan la versión 2 y no son compatibles con importadores anteriores que solo admiten la versión 1. No se ha comprobado con un controlador físico ni permite conectar dos entradas MIDI a la vez.

```sh
cargo test --locked --manifest-path crates/olooper-tablist-wry/Cargo.toml
```

La barra tiene un botón «Importar». En macOS selecciona archivos y carpetas en
el mismo diálogo; en otros sistemas el botón ofrece ambos selectores. Los
archivos individuales admiten SWF/EXE y audio personalizado; las carpetas se
buscan recursivamente para SWF/EXE sin seguir enlaces simbólicos y comparten
los límites de búsqueda. Al elegir contenedores se pregunta si extraer audio
y si copiar las fuentes; cancelar cualquiera de los diálogos cancela el lote.
Las opciones se aplican a todos los contenedores. Si eliges no extraer ni copiar,
se reproduce desde el SWF/EXE original sin ejecutarlo: mantén el archivo en su
sitio. El audio personalizado sigue el flujo de copia administrada. Las pistas
ya extraídas se conservan.

La vista «Tablist» conserva la barra lateral y el reproductor visibles. Presenta título, ruta, artistas o etiquetas, número de loops y fecha; permite buscar, navegar por páginas, descargar un resultado, elegir un looper aleatorio no descargado de todo el catálogo o pegar un enlace. La selección aleatoria compara el número de pistas importadas con el catálogo, como la interfaz anterior. La fila muestra «Descargado» cuando el catálogo declara un número positivo de loops y la biblioteca contiene al menos ese número de pistas del mismo looper; una importación parcial sigue permitiendo descargar. El auxiliar solo obtiene datos de red; la importación se realiza en el proceso Slint que ya tiene abierta la biblioteca, conservando el bloqueo entre procesos. Las descargas pasan por la importación administrada habitual y ocupan espacio en la biblioteca.

La prueba real de importación con una biblioteca temporal pasó durante el desarrollo de esta corrección. Una repetición posterior, el 5 de diciembre de 2026, alcanzó el catálogo pero falló al descargar los archivos; una comprobación separada con `curl` recibió un desafío HTTP 403 de Cloudflare. No se puede dar por validada la descarga en esa repetición ni atribuir con certeza la causa exacta de cada error de red.

Las descargas individuales de portadas y pistas no inicializan la aplicación gráfica auxiliar: así se evita una posible activación por cada archivo. La búsqueda y autorización aún necesitan el webview oculto. Falta comprobar el comportamiento de foco durante una descarga real en macOS.

Las líneas de protocolo del auxiliar están limitadas a 8 MiB y se rechazan si no son UTF-8; las descargas binarias conservan sus propios límites. La prueba automatizada cubre líneas excesivas y el límite entre cabecera y datos binarios, no una descarga real de red.

La búsqueda aleatoria de Tablist comprueba la cancelación entre páginas y consulta como máximo 100 páginas por intento. Si alcanza ese límite sin encontrar un resultado, indica que la búsqueda fue incompleta en vez de afirmar que todo el catálogo está descargado. Una petición de red ya iniciada aún debe terminar o fallar antes de atender la cancelación.

El menú contextual de una pista permite reproducirla, cambiar su estado de favorita y exportarla a una carpeta; los de playlists y loopers ofrecen acciones de navegación. Los botones CUE 2–4 aparecen para audio extraído: pulsar uno vacío lo guarda en la posición actual y pulsar uno asignado salta a él; clic derecho o Mayús+2–4 lo borra. Se guardan en los metadatos del audio administrado. Las pistas incrustadas solo admiten el CUE 1 fijo: para exportarlas se crea explícitamente un WAV en la carpeta elegida, sin extraer previamente el audio a la biblioteca. Los menús contextuales aún no tienen todas las acciones de la versión React.

La forma de onda dibuja un marcador numerado por cada CUE guardado y lo quita al borrar ese CUE. En las filas de audio WAV administrado, incluidos los WAV de Tablist, el menú contextual permite convertir a MP3 de 320 kbps. La conversión pide confirmación y sustituye el WAV administrado tras verificar el MP3 y sus marcadores Serato; conserva la fuente original.

El menú contextual de cada pista permite ajustar el BPM. La sugerencia se calcula en segundo plano usando el loop completo y el estimador de loop cerrado 4/4; no se guarda sin confirmación. Se puede editar o corregir una posible confusión de octava con ×2 y ÷2 (rango admitido: 20–300 BPM). El guardado marca el valor como manual. Los botones anterior y siguiente recorren circularmente la colección visible y la lista intenta mostrar la pista cargada, también cuando se elige con Random.

La tabla muestra pista, looper, BPM y duración como la interfaz anterior, además de favoritas. La barra lateral da prioridad a los loopers y carga sus miniaturas en segundo plano. Solo prepara las filas visibles y el botón de una pista inicia la reproducción cuando el motor confirma la carga. La forma de onda usa 4096 intervalos, calculados a partir del audio que ya tiene cargado el motor y reutilizados mediante la caché. La apertura inicial del catálogo, la importación y la preparación de la onda y la portada se hacen fuera del hilo de transporte. La búsqueda local aplica el filtro después de una pausa breve al teclear. El cursor de la onda interpola entre muestras de audio; al pausar, cambiar de pista o saltar se sincroniza con el motor. Puedes cambiar de posición pulsando la onda. Los botones de inicio y fin ajustan el bucle a la posición actual y guardan la región en la biblioteca.

Atajos fuera de los campos de texto: **Espacio** reproduce o pausa, **S** para, **L** activa o desactiva el bucle, **R** cambia de pista aleatoriamente, **↑/↓** recorren colecciones o pistas, **←/→** vuelven o entran y reproducen, **Mayús+←/→** saltan cinco segundos y **1–4** activan los CUE disponibles.

Random manual cambia a otra pista disponible de la vista actual. Random temporizado prepara el cambio para el final de bucle más cercano al intervalo; el contador muestra el tiempo hasta ese final (por ejemplo, 1:58 para dos vueltas de 59 segundos con un intervalo de dos minutos). Al cambiar de pista, el contador se ajusta al bucle nuevo. La transición audible real aún debe validarse. El contador de práctica acumula tiempo de reproducción y se puede reiniciar en la esquina superior derecha; es independiente de Random y no persiste al cerrar. La aplicación no recuerda la biblioteca.

La opción Archivo → Cancelar importación solicita una cancelación cooperativa y conserva los resultados ya confirmados. El recorrido inicial de carpetas comprueba la cancelación entre entradas y no importa un listado parcial; una operación de sistema o petición de red en curso no se interrumpe inmediatamente. La región y el estado del bucle de práctica se guardan en la biblioteca; en una playlist, el menú contextual permite subir o bajar pistas en su orden completo, incluso si hay un filtro de búsqueda.

Al soltar un SWF o EXE sobre la ventana, se importa desde su ubicación sin
copiarlo ni extraer su audio. En la biblioteca, haz doble clic en el título
o arrastra la pista sobre la onda visible para reproducirla. Si el archivo
falta, la ventana indica dónde se esperaba y permite localizarlo o quitar la
pista o el looper del catálogo. **Archivo → Ver importación** recupera el
detalle de la última importación de la sesión, incluidos los errores por
archivo o pista. Véase la [especificación de arrastre y reparación](../specs/380-importar-arrastrando.md).

El guardado de la región se hace de forma síncrona en el trabajador de transporte y puede retrasar controles si SQLite está ocupado. Para moverlo a otro hilo hay que garantizar el orden de escrituras y que la carga posterior de una pista o biblioteca observe la última región, además de comunicar fallos y completar los guardados pendientes al cerrar.

Las ventanas independientes de Audio y MIDI permiten elegir salida y par estéreo, frecuencia y búfer, lanzar una prueba L/R y observar niveles digitales, así como conectar entrada/salida MIDI y aprender o borrar asignaciones. Incluyen navegación de biblioteca con botones o encoder CC relativo y borrado de CUE. Los mapas se pueden importar y exportar en el formato compatible con las acciones implementadas; el bucle interno no puede exportarse a ese formato. La selección de audio y los mapas por entrada se guardan en preferencias separadas de Slint; estas asignaciones se cargan al conectar de nuevo la entrada. Aún faltan el metrónomo MIDI, presets integrados, reconexión automática y preferencias completas. La salida MIDI intenta enviar mensajes de LED, sin validación física. Tampoco se han probado físicamente ruteo de audio ni Windows. El menú Atajos muestra las teclas disponibles.

La ventana de asignación MIDI agrupa acciones por función, identifica la entrada conectada y resalta la acción que espera una señal. El aprendizaje se puede cancelar desde la fila activa o cerrando la ventana. Si se reasigna un control ya utilizado, la ventana indica qué acción perdió esa asignación.

Mientras reproduce una pista con portada, tras un minuto sin interacción en la ventana se muestra la portada ampliada; la actividad la cierra. En **Preferencias → Pantalla…** se puede cambiar el tiempo en segundos (0 la desactiva), elegir onda estrecha, normal o amplia, u ocultarla. En ese caso permanece una franja compacta con título, BPM y Pitch. En macOS se añade experimentalmente una entrada nativa «Preferencias…» al menú de la aplicación con ⌘,; el menú propio se mantiene como alternativa. La integración nativa aún requiere validación interactiva. Los ajustes se guardan en `display.json` dentro de las preferencias independientes de Slint; no modifican la biblioteca. El prototipo aún no ofrece edición completa de playlists ni todas las preferencias anteriores. Las pruebas automatizadas usan bibliotecas temporales, verifican el clic sobre el botón de una pista y comprueban que el motor reproduce un WAV, avanza y se puede pausar. También prueban que el SWF sigue siendo la fuente de reproducción, la copia opcional por carpeta y que se generan los picos de la onda. No evalúan lo que se oye, el rendimiento con bibliotecas grandes ni las transiciones temporizadas reales. Windows queda pendiente.

En **Preferencias → Pantalla…** se pueden ocultar las playlists y la columna BPM sin modificar el catálogo. Ocultar la columna no afecta al BPM del reproductor; el editor sigue accesible desde el menú contextual de la pista. Con la columna visible, un doble clic en el valor abre **Ajustar BPM…**. El menú contextual de un looper o de **Todas las pistas** permite reanalizar su BPM y revisar archivos ausentes. La edición de BPM admite escritura directa y pulsación repetida de «Tap tempo»; hay que guardar el resultado explícitamente.

El menú contextual también permite quitar pistas y loopers del catálogo. El tratamiento de sus archivos gestionados depende del tipo de looper, como se detalla más abajo; los originales externos se conservan. Eliminar una playlist conserva sus pistas. Estas interacciones requieren aún comprobación manual en la interfaz.

Al finalizar una importación, la lectura del catálogo se realiza en el trabajador de importación mediante una conexión SQLite de solo lectura, sin repetir migraciones ni recuperación. El transporte sigue atendiendo órdenes durante esa lectura. Cuando está parado y sin cargas pendientes, el trabajador reduce la frecuencia de consulta del motor; una orden lo despierta inmediatamente.

Los filtros reutilizan el índice de pistas y sus textos normalizados, conservando el orden de las playlists. Al cargar una pista incrustada, el CUE 1 se muestra sin reabrir el catálogo. Las ventanas de Audio, MIDI y Atajos usan el mismo tema oscuro que la ventana principal; la barra de menús sigue siendo la nativa de macOS.

Medición sintética reproducible con `cargo test --locked --offline --manifest-path crates/olooper-slint/Cargo.toml benchmark_catalog_refresh_and_single_row -- --ignored --nocapture`: en este Mac Intel, con perfil de pruebas sin optimizar y diez muestras, el p50 de reconstruir filtro y filas fue 64,34 ms para 10.000 pistas y 655,34 ms para 100.000; recorrer las filas visibles y reconstruir solo la afectada tomó 0,25 y 2,31 ms respectivamente. Son datos de CPU para objetos sintéticos, sin SQLite, representación gráfica, escritura de favorita ni interacción real; no describen el rendimiento de una compilación de distribución ni garantizan fluidez.

El recorrido automatizado del trabajador local (biblioteca temporal, importación WAV, reproducción/pausa, CUE, conversión y playlist) pasó en macOS bajo `sandbox-exec` con `(deny network*)`, sin auxiliar Tablist junto al ejecutable de prueba. Se comprobó que la política rechazaba una conexión local con `Operation not permitted`. La prueba no equivale a una sesión gráfica completa ni a una escucha validada; Tablist sigue necesitando su auxiliar y acceso de red.

Cambio posterior a v16: al cambiar una favorita fuera de la colección Favoritas, el trabajador envía únicamente las filas afectadas en lugar de reconstruir el modelo completo; si cambian los términos de búsqueda o se está en Favoritas, recalcula la vista. El adaptador comprueba el identificador de la fila antes de actualizarla. Hay pruebas automatizadas y una medición sintética arriba, pero no se ha validado con una biblioteca grande real.

La cabecera y los controles del transporte están separados en componentes, incluidos CUE y el selector Random. Una prueba de renderizado por software comprueba que CUE 2–4 reciben clics en 880 × 560 y 1280 × 800 y que, al seleccionar el modo personalizado mediante la API de la prueba, el botón Aplicar entrega el intervalo. No verifica la selección mediante el desplegable ni sustituye la inspección visual en macOS o la transición audible.

En una medición sintética en Mac Intel con 100 000 pistas y 40 consultas, el filtro pasó de 47 ms a 12 ms por consulta; construir el índice llevó 38 ms. La medición excluye SQLite y el renderizado de la tabla.

Se incluye el renderizador acelerado FemtoVG y se conserva la alternativa por software (`SLINT_BACKEND=winit-software` al ejecutar desde terminal). La fluidez y compatibilidad real de la aceleración deben comprobarse en el Mac de destino; las mediciones anteriores con el renderizador por software no prueban su rendimiento.

En un Mac Intel con macOS 12.7.6, se compararon ambos renderizadores con el
mismo binario release, red bloqueada y perfiles temporales. Medianas de tres
arranques por caso; CPU en reposo como porcentaje de un núcleo:

| Catálogo | Renderizador | Primera ventana | CPU | RSS | Huella física |
|---|---|---:|---:|---:|---:|
| Sin biblioteca | FemtoVG | 0,56 s | 0,047 % | 71,2 MiB | 130,5 MiB |
| Sin biblioteca | Software | 0,50 s | 0,041 % | 114,9 MiB | 67,7 MiB |
| SQLite vacío restaurado | FemtoVG | 0,53 s | 0,051 % | 74,8 MiB | 156,7 MiB |
| SQLite vacío restaurado | Software | 0,40 s | 0,055 % | 116,8 MiB | 68,1 MiB |

`vmmap` muestra regiones IOAccelerator e IOSurface con FemtoVG y más
memoria residente en CoreAnimation y el asignador con Software. Los tamaños
virtuales de esas regiones no equivalen a su coste en `phys_footprint`.
Ninguna de estas corridas tenía audio ni pistas en memoria.

La 0.9.4 se midió en otra serie intercalada en el mismo Mac, con tres
arranques por configuración, sin biblioteca:

| Versión | Renderizador | Primera ventana | CPU en reposo | RSS | Huella física |
|---|---|---:|---:|---:|---:|
| oLooper 0.8.1 | WebKit | 0,313 s | 0,164 % | 182,7 MiB | 108,4 MiB |
| oLooper-R 0.9.3 | FemtoVG | 0,470 s | 0,055 % | 71,1 MiB | 165,1 MiB |
| oLooper-R 0.9.4 | FemtoVG | 0,425 s | 0,041 % | 59,6 MiB | 157,8 MiB |
| oLooper-R 0.9.4 | Software | 0,350 s | 0,041 % | 103,9 MiB | 61,5 MiB |

Con un WAV sintético silencioso de 20 s en una biblioteca temporal, la 0.9.4
abrió la salida y generó la onda en ambos modos. Durante la reproducción,
FemtoVG midió 125,9 MiB de huella física, 69,2 MiB de RSS y 0,67 % de CPU;
Software, 66,0 MiB, 112,9 MiB y 0,70 %. La prueba no midió tiempos entre
fotogramas ni latencia audible. Las tres muestras por caso no aíslan el
coste del icono ni justifican cambiar el renderizador por defecto.

En otra prueba de la 0.9.4 en el mismo Intel, con un catálogo temporal de
1.001 pistas y un WAV silencioso en reproducción, se enviaron 120 pasos
por teclado en seis segundos y se verificó la pista seleccionada al final.
Medianas de tres corridas por modo:

| Renderizador | CPU (% de un núcleo) | RSS | Huella física |
|---|---:|---:|---:|
| FemtoVG | 47,6 % | 82,6 MiB | 160,7 MiB |
| Software | 97,2 % | 121,8 MiB | 73,3 MiB |

Software queda disponible en macOS desde **Preferencias → Pantalla** y
requiere reiniciar. FemtoVG sigue siendo el predeterminado por su menor
CPU al desplazar la lista. La prueba no mide tiempos de fotograma ni
fluidez de redimensionado.

Comparación en macOS Monterey Intel, compilaciones debug, perfiles temporales
sin biblioteca ni reproducción. Medianas de tres arranques por configuración,
con 8 segundos de muestreo en reposo después de la introducción:

| Configuración | Primera ventana | CPU (un núcleo) | RSS | Huella física |
|---|---:|---:|---:|---:|
| FemtoVG, antes de despertar por eventos | 1,88 s | 1,20 % | 84,5 MiB | 104,8 MiB |
| FemtoVG, por eventos | 1,45 s | 0,046 % | 84,3 MiB | 101,7 MiB |
| Software, por eventos | 1,42 s | 0,053 % | 127,9 MiB | 68,0 MiB |

Se mantiene FemtoVG como opción predeterminada. Software gasta menos huella
física en esta prueba, pero los arranques se solapan y el muestreo en reposo
no permite comparar la fluidez con la onda y la biblioteca activas.

El código de oLooper-R es MIT. Slint 1.12.1 se utiliza bajo su licencia
royalty-free para aplicaciones de escritorio; al distribuirlo deben respetarse
sus condiciones y mantenerse la atribución indicada en el README.
# Integración: recuperación ante fallos de hilos

La apertura de biblioteca y la importación comunican un error terminal si su
hilo sufre un panic, de modo que Slint libera el estado de operación y permite
reintentar. En importación se intenta releer el catálogo para mostrar cualquier
resultado ya confirmado; si falla esa lectura, se informa también del error.
Una regresión comprueba que el contexto de cancelación se limpia tras el panic.
No simula todos los fallos posibles de disco ni sustituye una prueba gráfica.

## Transporte y BPM

El transporte principal y Random comparten una fila; el intervalo personalizado
se introduce en ella. Se ocultan el control visual de volumen y el apartado
visual de loop, sin borrar regiones guardadas ni desactivar sus atajos o MIDI.
Pitch aparece sobre la onda junto al BPM calculado como BPM de catálogo por
velocidad / 100; si no hay BPM conocido se muestra «— BPM». Cambiar la
velocidad no modifica el BPM guardado en la biblioteca. La ventana de atajos
agrupa las acciones por reproducción, biblioteca y CUE. Hay pruebas de
renderizado software, pero falta inspección interactiva de estas novedades.

## Medición de integración y catálogo

Las búsquedas por ID al cargar una pista y guardar un CUE reutilizan el índice
existente; verifican además que el ID aún corresponda a la fila. En el mismo
benchmark sintético debug, 500 consultas de la última pista en 100.000
registros tardaron 1.093 ms con búsqueda lineal y 0,21 ms con índice. Es una
comparación del componente en memoria, no de la latencia total de carga.
La tabla actual formatea las filas bajo demanda y, al estrechar una búsqueda,
filtra el resultado anterior en vez de volver a recorrer todo el catálogo.

`OLOOPER_TIMING=1` activa las marcas de diagnóstico de arranque, catálogo y
transición. `click-handled` registra la recepción de un evento de ratón,
`play-accepted` la aceptación de la orden por el motor, y `wave-published`
la entrega de la onda a la interfaz. Ninguna de estas marcas mide por sí sola
la latencia física ni el instante en que el usuario oye o ve el resultado.

En macOS Monterey Intel, con un catálogo temporal de 100.000 pistas y
compilaciones debug, se midieron tres corridas por versión después de un
calentamiento. Medianas:

| Hito | Antes | Después |
|---|---:|---:|
| Primera ventana visible | 2,60 s | 2,72 s |
| Biblioteca publicada | 7,54 s | 6,31 s |
| Catálogo preparado → biblioteca publicada | 1.168 ms | 85 ms |
| Búsqueda: tres consultas sucesivas | 941 / 815 / 651 ms | 689 / 456 / 582 ms |

La apertura del catálogo mejoró en esta serie; la primera ventana no fue
más rápida. No se pudo medir el primer clic porque la inyección de ratón
no produjo una marca de recepción.

En un benchmark debug con 20 WAV sintéticos y salida ya abierta, la instalación
de PCM tardó 0,10 ms p50 / 0,30 ms p95 con precarga lista, frente a
25,42 / 34,27 ms sin precarga. La notificación de carga llegó en
0,075 / 0,535 ms, frente a 10,79 / 18,30 ms con sondeo. Se conservó la
política de precarga; la onda se publica sin esperar a la portada.
En seis cambios posteriores a la carga inicial, con dos pistas sintéticas,
la mediana desde la solicitud fue de 4,35 ms hasta aceptar la reproducción y
de 142 ms hasta publicar la onda. No se midió una versión anterior con el
mismo recorrido de transición.

En un microbenchmark optimizado de la rasterización (400 pares alternados,
imagen de 4.096 × 96 y mismos picos sintéticos), usar la simetría mantuvo
los píxeles idénticos y redujo la mediana de 1,41 ms a 0,96 ms (p95 de
2,93 a 2,33 ms). Incluye la creación de la imagen en CPU; no mide la
obtención de picos, la subida a GPU ni la transición completa.

En un microbenchmark optimizado de 100 pares con un JPEG RGB sintético
de 1.024 × 1.024, decodificar y preparar el búfer Slint midió 5,13 ms
antes y 5,10 ms después de decodificar directamente en él. La copia
anterior (3 MiB, antes en el hilo de interfaz) midió 1,18 ms de mediana
y ya no se realiza. El benchmark no mide la subida de la textura ni
la fluidez en pantalla.

En una serie posterior de tres corridas debug por versión, con 100.000
pistas sintéticas y dos rutas de audio, se compararon una espera de escritura
de 120 ms y otra de 45 ms con descarte de búsquedas obsoletas. Desde el envío
de tres teclas sucesivas hasta publicar sus filas, las medianas fueron
336 / 504 / 336 ms antes y 312 / 228 / 261 ms después. La primera solicitud
de redibujado tras publicar cada resultado llegó en menos de 1 ms; eso no
mide la presentación del fotograma.

En esa misma serie el traspaso de catálogo preparado a publicado bajó de
56 a 4 ms al adelantar la preparación de datos al hilo de apertura, pero
el tiempo total de apertura no mejoró (3,23 s antes y 3,31 s después).
En la versión instrumentada, leer y convertir las filas SQLite tomó
1.094 ms de mediana, comprobar archivos 211 ms, crear el índice 136 ms y
preparar los datos de presentación 116 ms. Las comprobaciones de archivos
se mantuvieron antes de publicar; la medición no representa catálogos con
miles de rutas distintas ni unidades de red.

Si se modifica una favorita mientras se prepara el resultado de una importación
o conversión, el adaptador conserva el último valor confirmado al incorporar
el catálogo leído en segundo plano. La conciliación solo actualiza ese campo
por ID, de modo que no sustituye datos nuevos como el formato convertido. Una
prueba determinista cubre ambos valores y la conservación del formato; no
simula todos los intercalados posibles de operaciones concurrentes.

En macOS Intel, en compilación de pruebas debug y sin contención deliberada,
100 guardados de práctica en una biblioteca temporal midieron mediana 0,62 ms,
p95 2,12 ms y máximo 3,48 ms. Se verifica el último valor tras reabrir. No
representa discos lentos ni esperas por otras operaciones: la escritura sigue
sincrónica y puede bloquear el transporte bajo contención. Se reproduce con
`cargo test --locked --offline --manifest-path crates/olooper-core/Cargo.toml benchmark_practice_persistence -- --ignored --nocapture`.

Antes de introducir filas bajo demanda, una medición sintética debug de la
reconstrucción del filtro y las filas tomó una mediana
de 80,18 ms para 10.000 pistas y 1.105,57 ms para 100.000; actualizar una fila,
0,27 ms y 3,54 ms respectivamente. No incluía SQLite ni dibujo. El benchmark
actual mide la publicación del modelo, el acceso a 30 filas y el refinamiento
de consultas: `cargo test --locked --offline --manifest-path crates/olooper-slint/Cargo.toml benchmark_catalog_refresh_and_single_row -- --ignored --nocapture`.
En la medición debug actual de 100.000 pistas, preparar todas las filas sin
caché tomó 1.240 ms de mediana, frente a 3,42 ms para publicar el modelo y
preparar 30 filas. Los tres refinamientos de búsqueda en memoria tardaron
39,4 ms, 6,05 ms y 0,68 ms; no incluyen el procesamiento de eventos ni el
dibujo de la interfaz.
Tras importar o convertir, la construcción del índice del catálogo se realiza
en el hilo de la operación antes de entregar el resultado al transporte; la
selección de filas y su publicación siguen en el transporte. No se ha medido
la latencia de interfaz antes y después en una sesión real.
# Ajustes de biblioteca, audio y transporte

- Al eliminar un looper descargado de Tablist o con audio extraído se solicita
  confirmación y se eliminan sus archivos gestionados junto con las entradas
  del catálogo. La carpeta se retira si queda vacía; no se borran archivos
  desconocidos ni originales externos. Para loopers incrustados se mantiene
  la elección de conservar o borrar copias gestionadas.
- Audio distingue el valor seleccionado «Sistema» de la frecuencia del flujo
  abierto. El búfer fijo se muestra como solicitado; cuando el sistema decide
  el tamaño, CPAL no lo proporciona aquí y se indica como desconocido.
- Reproducción y pausa comparten botón. Al pulsar acciones de la ventana
  principal se recupera el foco de sus atajos; el espacio también funciona
  en Tablist cuando no lo consume un campo editable.
- Volver al 100 % con bloqueo de tono restaura el audio original sin esperar
  a WSOLA. Otros cambios siguen requiriendo procesar el audio completo.

Estas mejoras requieren comprobación interactiva en macOS, especialmente el
foco, las columnas de Tablist y el dispositivo de audio real.
