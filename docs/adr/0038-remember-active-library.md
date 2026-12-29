# Recordar la biblioteca activa en Slint

Las preferencias de Slint guardan la ruta solo después de recibir la
confirmación del worker de que la biblioteca se abrió. La ruta es una
preferencia local, no pertenece al catálogo. Un fallo de apertura no guarda
otra ruta ni activa las importaciones. El arranque abre catálogos existentes;
crear un catálogo sigue siendo una acción explícita de la interfaz.

El arrastre agrupa eventos de la ventana y conserva la raíz de la biblioteca
original. El worker comprueba esa raíz de nuevo al admitir la importación,
porque la biblioteca puede cambiar antes de que la interfaz reciba la
notificación correspondiente.
