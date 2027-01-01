# 400 — Historial de práctica, retos y trofeos

## Estado

Primera entrega implementada en Slint: estadísticas, historial local opcional
y contador de racha. Los retos configurables y los trofeos quedan para después.

En la ventana, **Ver ejemplo** muestra datos sintéticos sin registrarlos.
**Volver al historial** recupera los datos reales. El registro se configura en
**Preferencias → Práctica**; sus datos pertenecen al perfil de la app,
independientemente de la biblioteca. Véase el ADR 0049.

## Objetivo

Ayudar a mantener el hábito de practicar mostrando el tiempo de práctica
acumulado y retos sencillos, por ejemplo, practicar al menos **X minutos**
por día durante varios días seguidos. Al completar hitos, la app puede
conceder trofeos o logros visuales.

## Comportamiento propuesto

- Registrar historial diario y acumulados por semana/mes, conservados al
  cerrar y volver a abrir la aplicación.
- Contar solo tiempo de reproducción activa de una pista; no contar pausas,
  carga, análisis, ventanas abiertas ni tiempo inactivo.
- Mostrar el progreso hacia la meta diaria y la racha actual, además del
  mejor registro personal.
- Permitir retos con umbral diario X y duración N días. Mostrar el progreso
  antes de conceder el trofeo, y conservar los trofeos ganados.
- Mantener los datos localmente, sin cuenta, red ni envío de telemetría.
- Evitar que cambiar de pista, buscar, pausar o reiniciar la app duplique
  tiempo; sumar intervalos de reproducción una sola vez.

## Acceso discreto en la interfaz

- Junto al contador de Práctica, un botón pequeño con icono de gráfica y
  etiqueta accesible «Estadísticas de práctica» abre directamente una ventana
  independiente, sin interrumpir la reproducción. El contador conserva su
  función actual.
- La ventana muestra una gráfica de minutos por día (7, 30 o 90 días), el
  total, los días con práctica y la media por día practicado. La gráfica
  se prepara al abrir la ventana o cambiar de período.
  La escala se ajusta al rango visible; las barras permiten consultar cada
  día con el ratón o con las flechas al enfocar la gráfica. El resumen muestra
  la proporción de días con práctica y el día con más tiempo registrado.
  También compara el total con los 7, 30 o 90 días inmediatamente anteriores,
  según el rango elegido. El periodo actual incluye el día en curso.
- Una llama junto a Práctica muestra los días consecutivos con al menos un
  minuto registrado. Si hoy aún no cumple la meta, la racha puede terminar
  ayer. Un día vacío separa dos rachas. El ejemplo no altera el contador.
- En Preferencias → Práctica, «Registrar historial» empieza desactivado.
  Desactivarlo deja de sumar tiempo sin borrar lo guardado ni afectar al
  contador de sesión. «Borrar historial…» pide confirmación y elimina los
  datos registrados y las rachas o trofeos derivados de ellos.

## Criterios de aceptación para una futura implementación

1. El historial sobrevive a reinicios y a la reapertura de la biblioteca.
2. Solo se suma reproducción efectiva; pausa, carga y análisis no suman.
3. Las transiciones de medianoche no pierden ni duplican intervalos.
4. Una racha se actualiza una vez por día y un trofeo no se concede dos veces.
5. Se puede consultar el tiempo de hoy y los retos sin bloquear el hilo de UI.
6. La persistencia usa cambios SQLite acotados, con migración y pruebas de
   recuperación ante cierres durante una sesión.

## Decisiones pendientes

- Umbrales configurables, duración de retos, hitos y catálogo de trofeos.
- Si las metas son predefinidas, configurables o ambas; permitir días de
  descanso y cómo afectan a una racha.
- Qué significa práctica efectiva cuando el audio está cargado pero detenido,
  se reproduce por una salida muda o hay una carga en el límite del día.
- Presentación accesible y discreta que no interrumpa la práctica ni convierta
  las rachas en presión negativa.

## Límites

Los trofeos son reconocimiento local, no una medida de habilidad, exactitud
rítmica ni calidad de práctica. No se debe inferir actividad fuera de la app
ni introducir comparaciones sociales sin una petición y un diseño aparte.
