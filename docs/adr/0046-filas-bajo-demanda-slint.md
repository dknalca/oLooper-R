# Filas de biblioteca bajo demanda en Slint

El trabajador conserva el índice de búsqueda y el orden del catálogo. La
vista envía los índices de las filas visibles y comparte solo los datos
necesarios para dibujarlas. `TrackModel` da formato a una fila cuando la pide
Slint, sin generar las restantes. Los cambios de BPM o favorita actualizan
la fila y notifican al modelo; un catálogo nuevo tiene datos propios.

Al ampliar una consulta se filtra el conjunto anterior solo si la consulta
normalizada nueva contiene la anterior. Al borrar o sustituir texto se
vuelve a consultar la colección. Se conserva el orden manual de las playlists.

La entrada, el trabajador y la publicación comparten una revisión de búsqueda.
Se invalida en la edición, antes de esperar el temporizador, para que un
resultado atrasado no sustituya la vista. Al abrir la biblioteca, la
preparación de etiquetas, grupos y orígenes Tablist se realiza junto al
índice, fuera del trabajador de reproducción.
