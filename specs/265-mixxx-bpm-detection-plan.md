# 265 — Plan: portar a Rust los sistemas de BPM de Mixxx y afinar nuestro detector

- Estado: **prototipo histórico evaluado; fusión no adoptada**. Tras la
  unificación de ramas, los módulos alternativos de detección de ataques y
  autocorrelación se conservan como código de referencia sin compilar. La
  implementación y pruebas originales completas permanecen en el historial
  Git de `main`. La calibración y validación con más música siguen pendientes.
- Fecha: 2026-12-17.
- Relacionado: specs 260 (detector actual por duración), 270 (reanálisis por
  lotes), 200 (hardening).

### Resultado de la prueba

Se implementaron en Rust una función de detección compleja por ventanas, un
estimador global de autocorrelación y un seguidor de pulsos con peine, Viterbi
y programación dinámica. Se evaluó una fusión experimental de correlación,
flujo espectral, función de detección y votos globales con pesos
0,50/0,20/0,20/0,05/0,05. Las señales sin resultado no participan en la media.
Las implementaciones son aproximaciones y no se ha demostrado equivalencia
numérica con Mixxx.

El SWF de referencia (SHA-256 `ab23c8c94d1ac7a2bc7f931a645bcfa5499ba3c100ee2ec99fe0a0a205996fd3`)
dio 122, 130 y 130 BPM para los sonidos 6, 11 y 16: los mismos valores que
antes de esta fusión. El sonido 6 tiene 61 BPM confirmados; 65 BPM para el 11
es una hipótesis, no una referencia confirmada. La prueba no verifica precisión
en otros loopers ni valida el rendimiento de importación.

De acuerdo con la regla de la fase 5, la aplicación conserva el detector
elegido para 0.9.3. La fusión experimental y su prueba original permanecen
en el historial, sin afectar importaciones ni reanálisis. La primera integración
además elevó indebidamente la confianza para pulsos ambiguos y un inicio
periódico, y se ensayó un techo basado en la evidencia anterior; esto no
demuestra que los nuevos votos estén calibrados. Para volver a evaluar su
integración hay que revisar las hipótesis, mantener los límites de memoria y
cancelación, repetir las regresiones y medir más muestras con BPM confirmados.

## 1. Petición y objetivo

El usuario pide «hacer una copia de los sistemas que usa Mixxx para la detección
de BPM y afinar el trabajo de nuestra app», posiblemente traduciendo esos
procesos a Rust, con un plan detallado.

Objetivos concretos:

1. Replicar el **comportamiento** de los dos detectores de BPM de Mixxx en Rust,
   dentro de `olooper-core`, con los mismos límites que el resto del análisis
   (memoria acotada, cancelación, sin bloquear el hilo principal).
2. Usar esas señales **complementarias** para afinar nuestro detector, en
   especial la ambigüedad mitad/doble tempo que todavía falla con el looper de
   calibración (61 BPM → 122; hipótesis 65 → 130).
3. No degradar las 312 pruebas sintéticas existentes ni tocar la biblioteca
   real del usuario.

## 2. Qué usa Mixxx (relevado de fuentes oficiales)

Mixxx selecciona un plugin de Beats en Preferencias → Waveforms → Beat
Detection ([guía de analizadores](https://github.com/mixxxdj/mixxx/wiki/Developer-Guide-Analysers)):

| Plugin | Origen | Salida |
| --- | --- | --- |
| `AnalyzerQueenMaryBeats` | qm-dsp (Queen Mary University) vía Vamp | posiciones de pulsos (beat map) |
| `AnalyzerSoundTouchBeats` | SoundTouch `BPMDetect` | un BPM medio (grid fijo) |

Ambos reciben audio por un flujo `initialize/processSamples/finalize` desde un
hilo de análisis en segundo plano. **Solo importan los algoritmos**; el
scheduler, el almacenamiento de beat maps y el resto de analizadores (key,
waveform, ReplayGain) quedan fuera de alcance.

**Copias locales de referencia** (solo para consulta durante la migración; no
entran en la build, no se versionan, viven en una carpeta ignorada):

```text
.dev/mixxx-bpm-reference/
├── mixxx/    analyzerqueenmarybeats.{cpp,h}, analyzersoundtouchbeats.{cpp,h}
├── qm-dsp/   DetectionFunction.{cpp,h}, TempoTrackV2.{cpp,h}
└── soundtouch/ BPMDetect.{cpp,h}
```

**Decisión: hay que migrar a Rust lo necesario** de esas copias para afinar
nuestro detector — es decir, reimplementar en `olooper-core` los algoritmos que
el plan describe en §2.1/§2.2 y que las fases 1–3 detallan, usando las copias
como referencia de comportamiento. Nada de ese código C++ entra en la build.

### 2.1 Queen Mary: `DetectionFunction` + `TempoTrackV2`

Configuración exacta de Mixxx
([`analyzerqueenmarybeats.cpp`](https://raw.githubusercontent.com/mixxxdj/mixxx/2.5.6/src/analyzer/plugins/analyzerqueenmarybeats.cpp)):

- Paso temporal `kStepSecs = 0.01161 s` (~86 Hz; 44.1 kHz → 512 muestras).
- Ventana FFT = `nextPowerOfTwo(rate / 50 Hz)` (44.1 kHz → 1024).
- `DFType = DF_COMPLEXSD` (dominio complejo), `dbRise = 3` (solo relevante para
  `DF_BROADBAND`), sin whitening adaptativo.
- Se descartan los **2 primeros** valores de la función de detección (ruido de
  arranque), igual que el plugin Vamp.

**Función de detección de ataques en dominio complejo** (`DetectionFunction::complexSD`):
para cada bin, con magnitud `m[t]` y fase `θ[t]`:

```text
dev   = princarg(θ[t] − 2·θ[t−1] + θ[t−2])      # desviación de fase (2ª diferencia)
valor += | m[t−1] − m[t]·e^(j·dev) |             # suma sobre todos los bins
```

Es decir: predice la magnitud esperada a partir de la fase y mide la distancia
compleja con la magnitud real. Los ataques descoordinan la fase y saltan.

**Rastreo de tempo** (`TempoTrackV2`), todo sobre la serie temporal de esa
función de detección (DF), con tasa `rate/step` (~86 Hz):

1. `filter_df`: pasa-bajo Butterworth orden 2, corte 0.4 (coeficientes
   `b=[0.2066,0.4131,0.2066]`, `a=[1,−0.3695,0.1958]`), aplicado
   **adelante y atrás** (fase cero).
2. `calculateBeatPeriod`:
   - Curva de pesos Rayleigh sobre lags `0..128` cuadros DF, con
     `rayparam = (60·44100/512)/inputtempo` (constante «mágica» fija en
     44.1 kHz/512, `inputtempo` por defecto 120 BPM). Sesga hacia ~120 BPM.
   - Ventanas de **512 cuadros DF (~6 s)** con paso **128 (~1.5 s)**.
   - Por ventana: umbral adaptativo (resta media local `i−8..i+7`, recorte en 0),
     autocorrelación normalizada, **banco de filtros de peine** de 4 elementos
     (`rcf[i] += Σ acf[a·i+b]·wv[i]/(2a−1)`), umbral adaptativo de nuevo y
     normalización a suma 1.
   - **Viterbi** sobre la matriz de rcf con matriz de transición gaussiana
     (`σ=8`, estados `20..108`) → trayectoria suave de periodo de pulso;
     `tempi = (60·rate/step)/beat_period`.
3. `calculateBeats`: programación dinámica (alpha=0.9, tightness=4) que elige
   posiciones de pulso con transiciones `exp(−0.5·(tightness·log((2μ−j)/μ))²)`
   en el rango `−2μ..−0.5μ`; retroceso desde el máximo de la puntuación final.

Parámetros expuestos: `inputtempo`/`constraintempo` (gaussiana en vez de
Rayleigh si se conoce el tempo) y `alpha`/`tightness`.

### 2.2 SoundTouch: `BPMDetect`

([cabecera y algoritmo documentado en `BPMDetect.h/.cpp`](https://github.com/rspeyer/soundtouch)):

1. Descimación a ~1 kHz por promediado (anti-alias pobre pero suficiente) y
   mezcla a mono.
2. Envolvente: `|muestra|`, recorte por debajo de ~0,5·RMS adaptativo (constante
   de tiempo ~10 s) y suavizado exponencial (`decay=0.7`).
3. Autocorrelación acumulada de la envolvente solo en el rango de lags
   correspondiente a `MIN_BPM=29` … `MAX_BPM=200`.
4. `removeBias` (resta el mínimo) y pico con interpolación parabólica
   (`PeakFinder`) → `BPM = 60·(rate/decimateBy)/posición_pico`.

Barato, un solo número, sin seguimiento de pulsos.

## 3. Nuestro detector actual (punto de partida)

- `analysis_loop.rs::estimate` (modo `PerfectLoop4_4`): genera candidatos
  **exactos por duración** `BPM = 240·compases/duración` (20–300), puntúa cada
  uno con correlación de envolvente de ataques en 3 ventanas de ≤16 s, agrupa
  familias mitad/doble, aplica prior `REGULAR_PHRASE_PRIOR=0.08`, y combina con
  evidencia espectral 70/30 (`analysis_spectral.rs`: flujo espectral con FFT
  propia de 1024, pliegue de fases en `PHASE_BINS=24`).
- Toques de confianza: `MIN_RHYTHM_SUPPORT=0.15`, techo 0.49 ante ambigüedad de
  octava, comprobación de soporte crudo en lag/2, lag, 2·lag.
- Problema abierto (spec 260): con el SWF real «The Eighth Wave Looper -
  REDUX», los sonidos 6/11/16 dan 122/130/130 frente a 61 confirmado y 65
  hipotético. La familia rítmica mejora con la señal espectral, pero la
  elección mitad/doble sigue sin resolverse.

## 4. Decisiones previas

### 4.1 Qué NO se porta

- Scheduler/hilos de Mixxx, beat maps persistidos, «fixed tempo», «fast
  analysis», detección de tono, waveforms.
- El detector QM Vamp `BeatTrack` completo (solo la ruta que Mixxx usa:
  `DetectionFunction` → `TempoTrackV2`).
- Reglas globales de orden creciente por looper (prohibido por la spec 260).

## 5. Arquitectura prevista en Rust

Módulos nuevos en `crates/olooper-core/src/`, cableados como
`#[path]` desde `analysis.rs`, igual que `analysis_spectral.rs`. **Migración a
Rust de lo necesario** a partir de las copias locales de referencia
(`.dev/mixxx-bpm-reference/`, §2) y de las descripciones de §2.1/§2.2:

```text
analysis_onset.rs      # Fase 1: función de detección en dominio complejo (DF)
analysis_xcorr.rs      # Fase 2: autocorrelación global estilo SoundTouch
analysis_beattrack.rs  # Fase 3: filtro + peine + Viterbi + PD de pulsos
```

Requisitos comunes a los tres (heredados de nuestras reglas):

- Streaming por ventanas de ≤16 s, buffers propios acotados; sin asignaciones
  por muestra (FFT in-place reutilizando la de `analysis_spectral`).
- `cancelled: &impl Fn() -> bool` comprobado por bloques; `work_guard()` de
  memoria; entradas inválidas/silencio → `None`.
- `f64` en la lógica de puntuación; constantes con comentario del porqué.
- Ningún `unsafe`, ninguna dependencia nueva sin revisión (la FFT y el filtro
  se implementan a mano; los coeficientes Butterworth son datos publicados).

### Adaptaciones necesarias (Mixxx asume pistas largas; nosotros loops cortos)

1. **Ventanas de 6 s del Viterbi**: un loop de 4 s tiene ~345 cuadros DF y el
   bucle `i+512 < df_len` no genera **ninguna** columna. Solución: analizar el
   loop **repetido 2–3 veces** (es perfectamente periódico, es legal y elimina
   también los artefactos de borde) o escalar `winlen/step` a
   `min(512, df_len/2)`. Probar primero la repetición; documentar la elección.
2. **Prior Rayleigh centrado en 120**: exactamente la familia equivocada para
   61 BPM. Mitigaciones a probar en la Fase 4: (a) `constraintempo=true` con
   `inputtempo` = candidato de duración más cercano; (b) sin prior (pesos
   planos) y dejar que el peine decida; (c) promedio de votos de Viterbi y
   SoundTouch. **Ninguna se elige sin medir** con el SWF de calibración.
3. **`rayparam` usa 44.1 kHz fijo**: replicar la fórmula tal cual primero
   (fidelidad al oráculo) y, si se detecta sesgo en otras tasas, usar la tasa
   real como variante documentada. **Decidido (usuario): solución aceptada.**
4. **Conteo de pulsos por loop** (oportunidad específica de loops): si
   `calculateBeats` devuelve N pulsos dentro de la duración D, entonces
   `BPM = 60·N/D` y `compases = N/4` dan directamente el número de barras del
   candidato de duración. Es la señal más prometedora para romper 61 vs 122;
   exige manejar el borde del loop (pulsos en los primeros/últimos 50 ms).
   **Decidido (usuario): aceptado, con la premisa de que casi todos los loops
   serán 4/4** — `compases = N/4` es la regla habitual; mantener de todas
   formas la tolerancia a frases de 3/5 barras que ya existe en el detector
   (familias por `odd_bars`) por si un loop no es 4/4.

## 6. Fases de implementación

Cada fase termina con: pruebas nuevas + suite completa + `cargo fmt --check` +
`git diff --check` + actualización de la spec 260 con la medición real.

### Fase 0 — Banco de pruebas (sin código de detector)

- Banco de calibración: sonidos 6/11/16 del SWF real (61 confirmado, 65
  hipótesis) vía el test ignorado existente `tests/real_looper_tempo.rs`
  (`OLOOPER_TEMPO_SWF/HASH/IDS`), **solo lectura**.
- (Opcional, manual) Oráculo: ejecutar Mixxx o `sonic-annotator` + plugin QM en
  una máquina con red para capturar BPM/pulsos de referencia de esos mismos
  sonidos y de las señales sintéticas; guardar resultados en la spec, no binarios.
- Criterio: tabla línea base actual (122/130/130) escrita en la spec 260.

### Fase 1 — `analysis_onset.rs`: ataques en dominio complejo

- Ventana de Hanning, paso 0,01161 s, FFT reutilizada (1024), historia de
  magnitudes y fases por bin, `princarg`, suma de distancias complejas; descarte
  de los 2 primeros cuadros.
- Salida: serie DF normalizada (media 0, valores ≥0 como la actual).
- Pruebas: chasquido aislado produce pico y un tono continuo no; cancelación;
  igualdad determinista; coste acotado en bucle largo (15 min no debe reservar
  más que ~`rate·0.01161` cuadros × bins).
- Integración: sustituir/complementar el flujo espectral actual como **tercera**
  señal de `pulse_support` (pesos 0.6/0.2/0.2 provisional) o como reemplazo del
  flujo actual si gana en la medición. **Comparar en sonidos 6/11/16 antes de
  fijar pesos.**

### Fase 2 — `analysis_xcorr.rs`: BPM global estilo SoundTouch

- Mono por promediado, envolvente con recorte RMS y `decay=0.7`, acumulación de
  autocorrelation solo en lags de 29–200 BPM, `removeBias`, interpolación
  parabólica.
- Salida: `Option<f64>` (BPM global) + pico relativo (confianza).
- Pruebas: clicks a 60/90/120/174 → within tolerance; ruido → bajo pico o
  `None`; silencio → `None`; cancelación; sintético de 15 min acotado.
- Integración: **voto independiente** para elegir familia mitad/doble solo cuando
  el margen entre las dos mejores familias es pequeño (< `CLEAR_FAMILY_MARGIN`),
  nunca como sustituto de los candidatos por duración.

### Fase 3 — `analysis_beattrack.rs`: TempoTrackV2

- `filter_df` (Butterworth 2 orden, adelante/atrás), Rayleigh/gaussiano,
  RCF de peine con umbral adaptativo, Viterbi (`σ=8`, estados 20..108), PD de
  pulsos (alpha/tightness).
- Entrada: la serie DF de la Fase 1 (si no está lista, usar temporalmente el
  flujo actual como aproximación marcada `TODO(oracle)`).
- Salida estructurada: `beat_period` por cuadro, `tempi` medio, posiciones de
  pulsos en cuadros DF.
- Pruebas unitarias por componente (filtro: respuesta a impulso conocida;
  peine: acf de clicks → rcf pico en el lag correcto; Viterbi: trayectoria
  constante en ruido con tendencia; PD: clicks a 120 → pulsos a 0,5 s) +
  integración con loop repetido (§5.2) + cancelación + memoria.
- Sin integrar aún en `estimate`; exponer solo bajo test.

### Fase 4 — Integración y afinado en `analysis_loop.rs`

- Nuevo punto de fusión documentado y con constantes propias:

```text
soporte_final = w1·correlación + w2·flujo/espectral + w3·DF + w4·voto_xcorr + w5·voto_Viterbi
```

- Camino de mayor apuesta: **conteo de pulsos → compases** (§5.2.4) para
  seleccionar directamente el candidato de duración; si el conteo es inestable
  (±1 pulso en el borde), caer a la fusión de puntuaciones.
- Reglas de confianza existentes intactas (`MIN_RHYTHM_SUPPORT`, techo 0.49,
  soporte crudo); las señales nuevas solo pueden **elegir entre candidatos ya
  generados por duración**, nunca inventar BPM fuera del conjunto.
- Modo `GeneralAudio`: mismo módulo, sin candidatos de duración; se limita a
  aportar la estimación de periodo al existente.
- Pruebas: todas las sintéticas siguen pasando (especialmente
  `plain_quarter_notes_keep_octave_ambiguity_visible`,
  `sustained_loop_without_attacks_…`, `three_and_five_bar_phrases…`);
  añadir regresión que fije el comportamiento con las señales nuevas.

### Fase 5 — Validación real y calibración

- Medición en sonidos 6/11/16 (y 21/26/31… si se amplía el conjunto) con la
  tabla antes/después en la spec 260.
- **Regla de no regresión:** probar también con otro(s) looper(s) del usuario
  (con su permiso, solo lectura) o al menos con las señales sintéticas de
  tempos «raros»; el orden creciente del looper de calibración NO se vuelve
  regla global.
- Si ninguna configuración de §5.2 mejora 61/65 sin romper otras, se documenta
  el fallo y se conserva el estado actual (la spec 260 ya obliga a no declarar
  resuelto sin evidencia).

### Fase 6 — Rendimiento y entrega

- Latencia en **release** de importación con las tres señales (objetivo: sin
  regresión perceptible frente al actual; medir con el benchmark existente
  `benchmark_import_tempo_parallelism` y una nueva medición de `estimate`).
- Suite completa: core (312+), Slint (28), Wry (12), fmt, `git diff --check`.
- Actualizar spec 260 (estado, medición) y ADR si la fusión final cambia
  arquitectura. **No empaquetar .app ni hacer commit salvo petición.**

## 7. Riesgos y mitigaciones

| Riesgo | Mitigación |
| --- | --- |
| Prior Rayleigh sesga a 120 (familia equivocada para 61) | Variantes sin prior / con `inputtempo` de duración; medición obligatoria antes de fijar |
| Viterbi sin columnas en loops cortos | Repetir loop 2–3× o escalar ventanas (§5.2.1) |
| Viterbi O(T·Q²) caro | Q=128 fijo; T acotado por 16 s de cuadros; medir en Fase 6 |
| Regresión en las 312 pruebas sintéticas | Fusión conservadora; ninguna señal nueva sustituye a los candidatos por duración; suite como puerta de cada fase |
| Coste de la DF por bin (sin `exp` por muestra) | Forma rectangular: `|m[t−1] − m[t]·(cos dev, sen dev)|` solo donde hace falta; FFT ya amortizada |
| Oráculo Mixxx no disponible sin red | Fases 1–4 no dependen del oráculo; la comparación queda como paso opcional manual |
| Afirmar mejoras sin medir | Cada fase exige tabla antes/después en spec 260; si no mejora, se revierte la fusión (los módulos pueden quedarse en desuso detrás de constantes) |

## 8. Criterios de aceptación globales

- [ ] Cada módulo nuevo con pruebas unitarias de cancelación, memoria acotada y
      al menos una señal real o sintética con referencia conocida.
- [ ] Sonidos 6/11/16 medidos con la nueva fusión; tabla antes/después en
      spec 260 (mejora de familia al menos en 61 sin empeorar 11/16 — objetivo,
      no garantía documentada como lograda hasta medirla).
- [ ] Ninguna regresión en core/Slint/Wry, fmt y `git diff --check`.
- [ ] La ambigüedad mitad/doble no resuelta se comunica con confianza < 0.5,
      nunca como valor seguro.
- [ ] Sin cambios en biblioteca del usuario, sin commits ni bundles salvo
      petición explícita.

## 9. Esfuerzo estimado

| Fase | Tamaño relativo | Dependencias |
| --- | --- | --- |
| 0 Decisiones/banco | S | ninguna |
| 1 DF complejo | M | Fase 0 |
| 2 xcorr SoundTouch | S | ninguna (paralela a 1) |
| 3 TempoTrackV2 | L | Fase 1 |
| 4 Fusión y afinado | M–L | Fases 1–3 |
| 5 Validación real | M (iterativo) | Fase 4 |
| 6 Rendimiento/docs | S | Fase 5 |

Las fases 1 y 2 son independientes y pueden desarrollarse en paralelo; la 3 es
la más delicada (Viterbi + peine) y la 4 la que decide si el trabajo compensa.

## 10. Referencias (documentación, no código copiado)

- Mixxx, *Developer Guide: Analysers*:
  <https://github.com/mixxxdj/mixxx/wiki/Developer-Guide-Analysers>
- Mixxx `analyzerqueenmarybeats.cpp` (parámetros exactos):
  <https://raw.githubusercontent.com/mixxxdj/mixxx/2.5.6/src/analyzer/plugins/analyzerqueenmarybeats.cpp>
- Mixxx `analyzersoundtouchbeats.cpp`:
  <https://raw.githubusercontent.com/mixxxdj/mixxx/2.5.6/src/analyzer/plugins/analyzersoundtouchbeats.cpp>
- qm-dsp (`DetectionFunction`, `TempoTrackV2`, `MathUtilities`):
  <https://github.com/c4dm/qm-dsp>
- SoundTouch `BPMDetect` (descripción del algoritmo en la cabecera):
  <https://github.com/rspeyer/soundtouch>
- Papers del grupo de Queen Mary sobre detección de ataques en dominio complejo
  y rastreo de pulsos: enlace exacto a verificar en la Fase 0 (no citar sin
  comprobar).
