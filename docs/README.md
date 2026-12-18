# Índice de documentación de oLooper-R

## Información vigente

- [README del proyecto](../README.md): descarga, funciones, compilación y
  pruebas en macOS y Windows.
- [Prototipo Slint](prototipo-slint.md): funcionamiento, opciones y límites
  conocidos de la interfaz, el núcleo y Tablist.
- [Instrucciones para colaboradores y agentes](../AGENTS.md): arquitectura,
  pruebas y precauciones de seguridad y datos.
- [Registro de versiones](../CHANGELOG.md): versión 0.9.2 y versiones históricas.
- [Notas de oLooper-R 0.9.2](release-0.9.2.md): paquete macOS Universal 2 y límites.
- [Notas de oLooper-R 0.9.1](release-0.9.1.md): descargas y límites de Windows.
- [Licencia](../LICENSE): código del proyecto bajo MIT; el README enlaza las
  condiciones y atribución de Slint.

La aplicación de escritorio usa Slint y Rust. Tablist necesita un auxiliar Wry
con webview para App Check. La publicación 0.9.2 incluye macOS Universal 2 y
Windows x64 continúa en 0.9.1. Los dispositivos físicos requieren validación
aparte. Consulta el README para distinguir la versión publicada de cambios
locales no publicados.

## Registros históricos

Las [especificaciones](../specs/), [decisiones arquitectónicas](adr/), auditorías,
capturas y notas de versiones anteriores pueden describir React, Tauri, Node o
scripts retirados. Son evidencia del contexto y las decisiones en su fecha, no
una garantía de comportamiento actual. En particular:

- [Plan de migración](../specs/350-nucleo-rust-e-interfaz-nativa.md) y
  [referencia inicial](referencia-migracion-rust.md).
- [Guía de código anterior](codebase-guide.md),
  [README anterior](README-tauri-historico.md) e
  [instrucciones históricas de macOS](macos-release.md).
- [ADR 0026](adr/0026-unsigned-macos-distribution.md): política vigente de
  distribución de macOS sin firma ni notarización.

Una decisión antigua puede seguir siendo relevante para el núcleo, pero debe
contrastarse con el código y las instrucciones vigentes antes de aplicarla.
