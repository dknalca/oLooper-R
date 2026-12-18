# oLooper-R 0.9.2

Publicación experimental para macOS Intel y Apple Silicon.

- BPM automático: si las últimas cinco pistas analizadas de un mismo contenedor
  SWF/EXE siguen una tendencia estable, se usa esa secuencia para corregir
  sugerencias débiles compatibles con frases musicales comunes.
- Las pistas manuales, los contenedores distintos y otras fuentes no aportan
  contexto. La confianza de una estimación corregida no aumenta.
- La elección mitad/doble continúa siendo ambigua si el audio no aporta evidencia
  suficiente. En ese caso se favorece la lectura de dos compases sin elevar la
  confianza.
- Paquete macOS Universal 2 (Intel x86_64 y Apple Silicon arm64), sin firmar ni
  notarizar; requiere macOS 11 o posterior.

Windows x64 continúa disponible en [0.9.1](https://github.com/dknalca/oLooper-R/releases/tag/v0.9.1).
No se declara validación interactiva en macOS 11, Windows, periféricos de audio o
MIDI. Usa una copia de prueba de tu biblioteca.

Código de oLooper-R bajo MIT. **Interfaz creada con [Slint](https://slint.dev/)**,
que se utiliza bajo su
[licencia royalty-free para aplicaciones de escritorio](https://github.com/slint-ui/slint/blob/v1.12.1/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md).
