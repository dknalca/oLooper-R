# 380 — Arrastrar loopers, reproducir pistas y consultar importaciones

## Biblioteca al arrancar

- Slint recuerda la última biblioteca abierta correctamente y trata de reabrirla.
  En modo portable, si la ruta recordada no está disponible, puede abrir la
  biblioteca existente junto al ejecutable.
- Si no consigue abrir ninguna, ofrece **Crear biblioteca…** y **Seleccionar
  biblioteca…**. Crear requiere una carpeta vacía y confirmación; arrancar la
  aplicación no crea una biblioteca.
- Los archivos soltados antes de abrir una biblioteca se descartan. Si se cambia
  de biblioteca antes de procesar un arrastre, hay que volver a soltar los archivos.

## Archivos externos

- Al soltar archivos SWF o EXE sobre la ventana con una biblioteca abierta, se
  agrupan los eventos recibidos y se inicia la importación existente.
- La importación automática no extrae audio ni copia el contenedor. Es necesario
  conservar el archivo original accesible; para elegir otras opciones se usa
  el diálogo de importación.
- No se aceptan otros tipos ni se inicia otro trabajo mientras hay una
  importación activa. La biblioteca debe seguir siendo la misma al iniciarse
  el trabajo. No se ejecutan los archivos importados.
- Validar manualmente el arrastre desde Finder y en Windows antes de declarar
  compatibilidad de interfaz en esas plataformas.

## Pistas de la biblioteca

- Un clic sobre el nombre selecciona la pista; un doble clic o su botón de
  reproducción la carga y reproduce. El icono de favoritos conserva su acción.
- Arrastrar una fila sobre la forma de onda visible activa el mismo recorrido
  de reproducción. La onda se resalta cuando acepta la pista. Soltar fuera,
  salir de la ventana o perder el foco cancela el gesto.
- Una prueba de renderizado y eventos verifica el clic, el doble clic y el
  arrastre válido e inválido. Queda pendiente comprobar el gesto en una ventana
  nativa real.

## Informe de importación

- La ventana muestra el archivo y la etapa actual, el avance si el total es
  conocido y el resultado por archivo o pista. Al seleccionar un resultado se
  puede leer el motivo completo del error.
- Cerrar la ventana no cancela el trabajo. **Archivo → Ver importación** permite
  recuperar el informe de la sesión. La cancelación es cooperativa y conserva
  las pistas ya incorporadas.

## Audio ausente

- Si la pista seleccionada no tiene un archivo accesible en la ruta esperada,
  el intento de reproducción muestra el nombre y la ruta. Se puede seleccionar
  un archivo en otra carpeta o quitar del catálogo esa pista o su looper, con
  confirmación y sin borrar archivos.
- Para un SWF/EXE se exige el mismo contenido (SHA-256). Las pistas que comparten
  una fuente externa se vinculan a la nueva ruta; una copia gestionada se
  restaura a la ruta anterior. El audio gestionado se valida por extensión,
  frecuencia, canales y duración, sin comparar su contenido con un hash
  histórico. La restauración nunca sustituye un destino existente y conserva
  la identidad de la pista y las referencias de playlists.
