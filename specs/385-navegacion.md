# Navegación de biblioteca y controles

- Opciones reúne preferencias, audio, MIDI, atajos e informes. F1 abre la ayuda.
- Ctrl/⌘ + F enfoca el filtro de la colección. Al escribir se vuelve desde
  Tablist a la biblioteca. Intro devuelve el foco al teclado sin reproducir.
  La × limpia el filtro. Esc cancela primero el arrastre o cierra Tablist;
  en la biblioteca limpia el filtro o deja la selección de pista.
- Las flechas desplazan las listas para mantener visible la selección. Intro
  entra en pistas o reproduce la seleccionada. Al actualizar las filas se
  conserva la selección por identificador si la pista sigue visible.
- Clic derecho sobre Todas las pistas: búsqueda, reanálisis completo e informe.
  El menú del looper conserva el análisis individual. El menú de pista distingue
  audio ausente y reserva el último puesto para eliminar de la biblioteca.
- En los botones CUE 2–4 el clic derecho ofrece borrar explícitamente el punto.
  CUE 1 permanece fijo. Mayús + 2–4 conserva su comportamiento directo.
## Navegación en catálogos grandes

Siguiente, Anterior y la precarga localizan el ID en el índice del catálogo
y buscan su posición en las filas visibles por búsqueda binaria. Las playlists
conservan su orden manual y se recorren en ese orden. Una playlist que ya
no existe devuelve una vista vacía.

Random prueba hasta ocho posiciones al azar en vistas de más de ocho filas.
Si ninguna es válida, cuenta los candidatos y elige uniformemente entre ellos.
Solo puede reiniciar el ciclo cuando se han agotado las pistas disponibles
distintas de la actual. Preparar una pista no modifica el historial.

El modelo entrega las filas formateadas bajo demanda. Cada resultado de
búsqueda o colección reutiliza los datos de presentación del mismo catálogo;
no genera campos de duración, formato o BPM para todas las coincidencias.
Ampliar una consulta conserva el orden y filtra las coincidencias anteriores.
Borrar o sustituir texto consulta de nuevo la colección completa.
La edición espera 45 ms tras la última pulsación antes de enviar la consulta.
Cada edición invalida inmediatamente la búsqueda anterior. El trabajador
descarta peticiones superadas y Slint comprueba de nuevo la revisión antes de
sustituir el modelo.
