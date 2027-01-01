# Precarga de transiciones en Slint

Slint reutiliza la caché acotada de audio decodificado del motor para
Siguiente y Random. El candidato aleatorio pertenece a la vista actual,
y anticipar su selección no modifica el historial. El motor puede adoptar
una decodificación anticipada cuando coinciden la clave, la fuente y la
identidad del archivo, usando los parámetros de la última petición.
Si se pide otra pista, el trabajo especulativo se cancela de forma
cooperativa. Cambiar de biblioteca invalida los trabajos y la caché anteriores.

Si Siguiente y Random apuntan al mismo ID, Slint conserva la elección aleatoria
pero solo prepara una solicitud de reproducción. La deduplicación del motor
sigue protegiendo las solicitudes que llegan en momentos distintos.

El motor permite al frontend registrar un aviso no bloqueante al manejar
una carga asíncrona o un fin de loop. Slint envía ese aviso a su cola de
comandos para consultar el estado sin esperar al próximo sondeo. Pausa,
selección y reproducción automática siguen bajo control del trabajador
de Slint para los cambios inmediatos.

La onda se publica antes de leer y decodificar la portada. Las dos
actualizaciones conservan la generación de carga y la interfaz descarta las
que no pertenecen a la pista actual. La búsqueda de portada consulta solo
la primera pista del grupo, en el mismo orden por ID.

La imagen de la onda sigue compartiéndose entre FemtoVG y software. El
trabajador rasteriza un solo lado del eje central y copia las filas al otro
lado. El diagnóstico distingue recuperación de picos, rasterización y
publicación; el tiempo de publicación no incluye el dibujo en pantalla.

La portada JPEG RGB se decodifica directamente en un búfer Slint en el
trabajador de imágenes. El hilo de interfaz entrega ese mismo búfer al
renderizador, sin copiar el RGB decodificado. Los JPEG en otros espacios
de color se convierten en el trabajador. Se mantienen los límites de
dimensiones y el descarte de actualizaciones de generaciones anteriores.
