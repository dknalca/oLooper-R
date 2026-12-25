# 0035 — Unificación de ramas con detectores de tempo divergentes

## Contexto

La rama de preparación 0.9.3 y la antigua `main` desarrollaron variantes
distintas del análisis de loops. La preparación documenta una medición
calibrada en once pistas de un mismo looper; no es validación independiente.
La antigua `main` también experimentó con señales y con una corrección basada
en el orden de las pistas, que no debe convertirse en una regla general.

## Decisión

El detector de loops de 0.9.3 permanece activo. Las alternativas anteriores
quedan conservadas en el historial Git, sin habilitar la corrección basada en
el orden de las pistas. Las mejoras compatibles de la otra rama, incluidas las
actualizaciones de seguridad y el análisis de audio general, se integran y
se comprueban con pruebas. Ningún resultado de un único looper demuestra
precisión general.

## Consecuencias

Las alternativas de tempo requieren comparación y validación independientes
antes de activarse. Esta integración de código no publica una versión ni
modifica la release existente.
