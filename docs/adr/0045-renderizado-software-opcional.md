# Renderizado por software opcional en macOS

FemtoVG sigue siendo el renderizador predeterminado. En macOS, Preferencias →
Pantalla permite guardar la selección de Software como alternativa de menor
huella física. La memoria residente y la CPU pueden comportarse de forma
distinta según el equipo y la carga.

Slint fija el renderizador antes de crear la primera ventana. La aplicación
lee `display.json` una sola vez al arrancar y reutiliza los valores al
inicializar Preferencias. Los archivos antiguos conservan el modo
predeterminado. Los cambios se aplican al reiniciar y una configuración
explícita de `SLINT_BACKEND` tiene prioridad.
