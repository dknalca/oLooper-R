# Selector de importación de archivos y carpetas

En macOS, el botón Importar usa `NSOpenPanel` con selección múltiple de
archivos y carpetas. Los demás sistemas conservan los selectores nativos
de `rfd` bajo un único botón.

El trabajador expande las carpetas antes de importar el lote. Las carpetas
comparten límites de búsqueda, cancelación y opciones de importación. La
búsqueda recursiva sigue limitada a contenedores SWF y EXE; el audio se
puede elegir explícitamente en el mismo lote.
