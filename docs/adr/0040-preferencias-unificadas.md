# Preferencias en una ventana

Las opciones de pantalla y biblioteca, audio, MIDI y la ayuda de atajos se
presentan en una única ventana de Preferencias con pestañas. Los accesos
existentes de menú y F1 abren directamente la pestaña correspondiente y
Cmd+, abre Pantalla. Los controles y sus preferencias guardadas se mantienen;
al entrar en Audio o MIDI se actualizan sus dispositivos, y al salir de MIDI
se cancela cualquier aprendizaje pendiente.

La ventana es también la fuente del estado de visibilidad: mientras esté
abierta se suspende la portada por inactividad, y solo la pestaña Audio
solicita refresco rápido de la interfaz con el transporte detenido.

## Estado de edición

Cada apertura inicializa Pantalla con los valores aplicados, incluso si se
entra por Audio, MIDI o Atajos. Cambiar de pestaña conserva el borrador.
Cerrar y volver a abrir descarta lo que no se guardó. El menú y las pestañas
comparten la transición que cancela el aprendizaje al salir de MIDI.

Los selectores de salida de Audio y MIDI actualizan sus listas sin reemplazar
el modelo de Slint, para que un refresco no restablezca el selector a la
primera opción después de aplicar una salida.
