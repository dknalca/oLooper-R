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
