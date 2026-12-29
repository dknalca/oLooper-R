# Identidad del audio restaurado

## Decisión

El formato, la duración y los canales no demuestran que un archivo sea el
audio asociado a una pista. La restauración automática solo acepta audio
personalizado cuyo hash coincide con el original registrado. Para los demás
casos, incluida la información histórica insuficiente o los metadatos de audio
modificados, se requiere consentimiento explícito; la interfaz avisa de que
se conservarán BPM, CUE y listas. Se siguen validando formato y duración. Los
contenedores SWF/EXE requieren siempre el hash original.

## Limitación pendiente

Esta decisión no resuelve la carrera entre la inspección de directorios y la
escritura por ruta cuando otro proceso puede modificar la biblioteca. Una
solución multiplataforma debe conservar las escrituras preparadas sin
sobrescritura y considerar tanto enlaces simbólicos como el movimiento
concurrente de directorios; abrirlos por descriptor no resuelve por sí solo
este último caso.
