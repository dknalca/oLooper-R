# 290 — Timed Random at the nearest loop ending

Status: implemented and included in the updated v0.8.0 release build.

## Behavior

Automatic Random treats its chosen interval as a target, and changes after the
complete lap whose ending is nearest to it. The nearest ending may be before or
after the requested time. Only future endings are candidates; an exact tie uses
the earlier one, and at least the current lap must finish.

For a 2-minute interval starting at the loop's beginning:

| Effective lap length | Chosen ending |
| --- | --- |
| 59 s | 2 laps, 1:58 (not 2:57) |
| 41 s | 3 laps, 2:03 |
| 70 s | 2 laps, 2:20 |
| 80 s | 1 lap, 1:20 (tie with 2:40) |
| 300 s | 1 lap, 5:00 (no completed earlier lap exists) |

- Use the active practice region and actual current position, not full-file
  duration if a smaller loop is set.
- Unlocked pitch uses region duration divided by playback speed. With pitch lock,
  native status already describes stretched PCM, so do not apply the rate twice.
- The countdown shows the chosen ending. Position/status polling recomputes the
  plan without restarting its interval. Speed, seeks and loop edits replan it.
- Pausing freezes the countdown; resuming continues the remaining interval.
  A manually loaded track starts a fresh interval. Decode/pitch preparation do
  not trigger a mid-track fallback while status is changing.
- Without looping enabled, the current region's one available ending is used.
  With no loaded audio, the existing ordinary interval can start a random track.
- Manual Random/R remains immediate, including when a timed change is queued.
- Disabling Random or changing its interval aborts an armed automatic request.

## Ownership of timing

The frontend computes the nearest end and starts preparation shortly beforehand:
one second of lead, limited to half a lap for short loops. Existing Random
prefetch supplies decoded candidates where possible. The countdown continues
while that request waits.

The timer never cuts the source. `AudioLoadRequest.at_loop_end` retains at most
one prepared buffer in the engine, and arms an atomic gate on the current source.
`LoopRegion` finishes every channel of its final frame before exhausting and
posting `LoopBoundaryReached`. The engine validates both request and source load
generations, rechecks file identity, commits and starts the prepared audio without
waiting for UI polling.

If decoding is too late for the selected ending, continue the current source and
use the first complete ending after the buffer becomes ready. Never cut a lap
in order to compensate for decoding delay. If the target disappears/changes,
report the error and preserve/restart the previous source instead.

Native Pause/Stop/Seek/loop/rate edits, a newer load, unload, and the explicit
cancel command clear an armed handoff. Cancelled decoder results and boundary
notifications must not replace a newer track. Cancelling a boundary request does
not cancel unrelated manual loads.

## IPC and persistence

- `player_load_library_track` accepts optional `at_loop_end` (default false).
- `PlayerStatus.boundary_pending` distinguishes a prepared boundary wait from
  active decoding (`loading`); transport stays usable while waiting.
- `player_cancel_boundary_load` cancels only boundary-owned pending work.
- `RandomSwitchOptions` transports `atLoopEnd` and an AbortSignal within React;
  the signal is not serialized over IPC. App handles aborts before and after
  admission, and keeps the existing newest-load-generation guard.
- No catalog migration or persistent setting changes.

## Verification

Synthetic tests cover nearest endings, ties, practice regions/position, pitch
lock/unlocked rate, pause/resume, live speed changes, countdown stability, manual
override and disabling an armed request. Native hardware-free tests cover stereo
frame completion, one-shot boundary notification, disarming without ending the
old loop, late decoder cancellation, and a full mixer-to-engine prepared handoff.

Native audio-device/driver transition latency still requires listening tests.
These automated tests verify source boundaries, not a universal zero-gap claim
across devices or different sample rates.

## Historial de sesión en Slint

Random manual y temporizado comparten un historial en memoria de las pistas
cargadas correctamente, incluidas las elegidas manualmente. Seleccionan
uniformemente entre pistas disponibles de la vista actual que no hayan
aparecido en el ciclo, excluyendo siempre la pista actual. Una precarga no
cuenta hasta que se completa. Si ya no quedan candidatas sin escuchar en esa
vista, comienza un ciclo nuevo sin repetir inmediatamente la pista actual.
Cambiar de biblioteca borra el historial; los cambios de filtro no lo borran,
pero pueden agotar el ciclo de la vista seleccionada y provocar su reinicio.

Slint prepara por adelantado el candidato de Siguiente y un candidato
compartido por Random manual y temporizado. Cambiar de pista o de vista
invalida la elección anticipada. Si se pide el candidato mientras se
decodifica, el motor reutiliza ese trabajo con los parámetros de la petición
más reciente. Si Random ya tiene un cambio preparado al final del bucle,
el botón Random puede adelantar ese cambio con el mismo audio.
## Medición de carga inmediata

`cargo test --locked --manifest-path crates/olooper-core/Cargo.toml
benchmark_loop_switch_decode_and_install -- --ignored --nocapture` ejecuta la
prueba manual con WAV sintético mono de ocho segundos. En macOS Intel (debug),
20 cargas por caso con salida ya abierta: sin precargar, p50 15,0 ms y p95
19,6 ms; una vez completada la precarga, p50 0,071 ms y p95 0,097 ms.

Se mide desde la solicitud al motor hasta instalar el PCM. No incluye
la cola de comandos de Slint, el búfer de salida, el primer sonido audible
ni el dibujo de la onda.

El motor avisa al trabajador de Slint al terminar una carga asíncrona.
El aviso no ordena reproducir: el trabajador consulta el estado y aplica
la selección y la intención de reproducción vigentes. Una carga ya
precargada se comprueba al atender el comando original. Random al final
del loop sigue arrancando el siguiente audio directamente en el motor.

El mismo banco de pruebas mide el retraso hasta observar el PCM listo:
sondeo de 16 ms, p50 4,54 ms y p95 20,58 ms; por aviso, p50 0,074 ms y
p95 0,148 ms (macOS Intel, debug, 20 muestras por mecanismo). El banco
usa el cliente del motor y no mide la cola de Slint ni el primer sonido
audible. Esos pasos y la primera onda visible requieren una prueba de
extremo a extremo.

La forma de onda y la portada se publican por separado y se validan por
generación. El diagnóstico `OLOOPER_TIMING=1` distingue la solicitud de
carga, la aceptación de Play por el motor y la entrega de la onda a Slint;
estos hitos no miden el primer sonido audible ni el primer píxel presentado.
