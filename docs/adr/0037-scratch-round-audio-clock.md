# Rondas de scratch sincronizadas con el audio

## Decisión

La señal de ronda se mezcla en la fuente de reproducción del bucle. Su estado
se actualiza sin bloqueos ni asignaciones en el hilo de audio; la configuración
se publica mediante un valor atómico. La cuenta arranca en el próximo límite
del bucle activo y mide cuatro pulsos por compás mediante el BPM de catálogo.
El avance tiene en cuenta la velocidad y la relación de duración de la señal
procesada con pitch lock. No se usa un temporizador de la interfaz.

La reconstrucción de la fuente reinicia la cuenta y espera al siguiente límite.
El cambio de pista o BPM desactiva la guía para evitar aplicar un tempo viejo.
Una detección automática del primer tiempo o de cajas queda fuera del alcance:
un BPM o corte incorrecto puede desplazar el aviso respecto de la música.

## Validación

Las pruebas sintéticas cubren el límite inicial, la cuenta a través de
repeticiones, estéreo, desactivación, velocidad y audio estirado. Las pruebas
automatizadas no sustituyen la comprobación de latencia, mezcla y sincronía en
dispositivos físicos.
