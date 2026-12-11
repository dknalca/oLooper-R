# oLooper-R 0.9.1

Publicación experimental para Windows x64.

- Instalador por usuario con opción de acceso directo en el escritorio.
- Versión portable de un solo ejecutable: elige o crea una biblioteca externa.
  Las preferencias se guardan por usuario en el ordenador anfitrión.
- Barra superior oscura alineada, icono de ventana y animación de inicio.
- Las bibliotecas nuevas creadas desde el portable admiten cambios de ubicación
  de los archivos gestionados. Las fuentes externas y carpetas vinculadas no se
  copian automáticamente. Al importar SWF/EXE, extrae el audio o copia la fuente
  para llevarla contigo. Si hay recuperación pendiente, vuelve a la ubicación
  anterior antes de mover la biblioteca.

Ambos ejecutables son **sin firmar** y SmartScreen puede mostrar un aviso.
Tablist necesita Microsoft Edge WebView2 Runtime y conexión a internet.
El portable se extrae en una carpeta temporal mientras se ejecuta. Windows,
periféricos MIDI/audio, Tablist y el traslado de un USB entre equipos aún
requieren validación interactiva y física. Usa una copia de prueba de tus datos.

No hay paquete macOS de esta versión; [0.9.0 para Mac Intel](https://github.com/dknalca/oLooper-R/releases/tag/v0.9.0)
sigue disponible.

Código de oLooper-R bajo MIT. **Interfaz creada con [Slint](https://slint.dev/)**,
que se utiliza bajo su [licencia royalty-free para aplicaciones de escritorio](https://github.com/slint-ui/slint/blob/v1.12.1/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md).
