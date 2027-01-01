# 180 — Animated startup intro and scratch quote

## Scope

Show a brief branded opening animation on app launch without delaying library
initialization or audio readiness.

## User-visible behavior

- Start with the oLooper logo large and centered, then animate it down to the
  logo's normal position in the main toolbar.
- Show one random scratcher quote from the curated list beneath the large logo,
  with its supplied author and source attribution where provided.
- Fade the quote before the logo reaches the toolbar, then fade the intro layer
  so the live app is revealed underneath.
- Respect the system reduced-motion preference with a shorter transition.
- Dismiss the overlay by clicking it or pressing Escape. A pending animation
  timer does not bring it back. The normal transition lasts 1.1 seconds.

## Acceptance criteria

- [ ] Each app launch chooses one quote and displays the correct attribution.
- [ ] The logo lands over the toolbar logo without leaving a second logo or
  blocking the app after the intro completes.
- [ ] Library setup and audio initialization continue while the intro animates.

## Slint implementation

The Slint interface displays an introductory overlay using the application icon
and a randomly selected attributed quote. Timers fade the quote, move the logo
to the header, then remove the overlay without waiting for library or audio work.
The main window gets its first redraw before the remaining UI and its dialogs
are initialized. Startup then requests the remembered library without waiting
for the overlay to finish.
On Windows the transition is shortened when system client-area animations are
disabled. Other platforms currently use the standard timing; system reduced
motion detection there remains pending. Timing and visual alignment still
require interactive verification across window sizes and platforms.

## Imagen de arranque

La ventana, la cabecera, la portada de reserva y la intro comparten un PNG
de 384 × 384. La intro lo muestra a un máximo de 176 px lógicos, por lo que
mantiene resolución para pantallas 2× con menos píxeles por decodificar. El
archivo original de 1024 × 1024 se conserva como recurso fuente.

## Medición del arranque

`OLOOPER_TIMING=1` registra el primer redibujado, el fin de la preparación de
la interfaz, la recepción de un clic y la publicación de la biblioteca como
hitos separados. El catálogo avisa al trabajador al terminar la lectura;
 reabrir la ruta ya guardada no vuelve a escribir la preferencia.

La preparación distingue la apertura de SQLite, lectura de metadatos,
comprobación de archivos, indexación y preparación de los datos de
presentación. La disponibilidad se comprueba antes de publicar el catálogo;
la carga de una pista sigue verificando su archivo.
