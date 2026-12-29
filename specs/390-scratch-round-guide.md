# Guía auditiva para rondas de scratch

En el transporte, **Rondas** permite activar o desactivar una señal breve
cada número elegido de compases de cuatro tiempos: 1–128, inicialmente 16.
Los botones 4, 8, 16 y 32 activan directamente esos intervalos; también se
puede introducir un valor personalizado.
Hace falta una pista cargada con BPM válido y el bucle activado. El conteo
espera al siguiente comienzo de la región de bucle activa y el primer pitido
marca el final de la primera ronda. No suena al activar la guía.

El conteo avanza con el audio, no con el reloj de la interfaz: se detiene al
pausar y continúa al reanudar, atraviesa repeticiones del bucle y acompaña los
cambios de velocidad. La señal se mezcla con la pista y comparte volumen y
ruta de salida. Buscar otra posición, parar, modificar la región, cambiar de
salida o reconstruir la fuente de audio reinicia el conteo y vuelve a esperar
al siguiente comienzo del bucle. Cambiar de pista o desactivar el bucle
desactiva la guía; cambiar o reanalizar el BPM también la desactiva.

La precisión musical depende del BPM almacenado y del corte del bucle; el
contador no detecta automáticamente el primer tiempo ni los golpes de caja.
Suena una señal sintética, no hay recursos de audio externos. **G** activa
o desactiva el aviso con el último intervalo utilizado. El intervalo se
recuerda al cerrar la aplicación; la guía arranca desactivada.
