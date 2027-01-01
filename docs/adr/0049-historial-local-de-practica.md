# Historial de práctica local por perfil

El historial se guarda en `practice.sqlite` junto a las preferencias del perfil
(también en modo portátil), independientemente de la biblioteca abierta.
La base incluye su propia preferencia de registro, desactivada por defecto.
Cada día conserva un total de milisegundos, sin nombres de pistas ni sesiones.

El trabajador del historial recibe las transiciones de reproducción del
trabajador de transporte. Acumula tiempo monotónico en el día civil local,
parte intervalos que cruzan medianoche e ignora huecos de muestreo superiores
a dos segundos. Guarda lotes cada 15 segundos, al parar y en el cierre normal.
El historial no determina si el usuario practicó físicamente o si el equipo
emitió sonido audible. Viajar no reclasifica los días ya guardados.

La ventana solicita solo el rango seleccionado. El ejemplo se genera en
memoria, se identifica como tal y nunca se escribe en la base. Borrar
historial vacía los totales guardados y los pendientes, y mantiene el estado
del registro elegido por el usuario.

La racha se calcula sobre los totales guardados con un umbral de un minuto
por día. Se vuelve a calcular tras guardar, borrar o cambiar de día; en
reposo el cambio de fecha se comprueba como máximo una vez por minuto.
