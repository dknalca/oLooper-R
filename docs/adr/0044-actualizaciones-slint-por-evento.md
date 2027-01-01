# Actualizaciones de Slint por evento

Los trabajadores envían actualizaciones por el canal habitual y solicitan al
bucle de Slint que lo atienda. Hay como máximo un aviso pendiente; al
procesarlo se leen hasta 64 entradas para ceder el turno al dibujo y a la
entrada del usuario. Si se alcanza el límite, se solicita otro turno.

El temporizador de 16 ms se reserva para animar el transporte en reproducción.
El trabajador publica solo cambios de estado; consulta el motor cada 500 ms
en reposo para detectar fallos asíncronos, cada 100 ms si hay trabajos en curso,
y cada 16 ms durante reproducción, carga, preparación de tono o prueba de audio.
Sin entrada MIDI conectada, ese trabajador espera un comando sin temporizador.
