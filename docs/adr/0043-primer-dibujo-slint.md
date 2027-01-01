# Primer dibujo antes de inicializar la sesión de Slint

La ventana principal se muestra antes de preparar los diálogos y arrancar
los trabajadores de la sesión. El primer `RedrawRequested` programa esa
inicialización para después de que Winit procese el dibujo. Así la primera
ventana no espera a la configuración de los diálogos ni a la apertura del
catálogo. Se conserva un único bucle de eventos y la sesión mantiene vivos
los diálogos y su temporizador hasta que termina el bucle.

La apertura del catálogo despierta al trabajador al terminar la lectura,
sin esperar el intervalo de sondeo. Al reabrir la ruta ya recordada no se
reescribe `library.json`. Los hitos de arranque se pueden medir por separado
con `OLOOPER_TIMING=1`.
