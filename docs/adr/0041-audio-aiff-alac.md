# Decodificación de AIFF y Apple Lossless

El núcleo usa Symphonia directamente para AIFF/AIFC e ISO BMFF. La primera
pista con códec de audio compatible se decodifica por paquetes, reutilizando
el búfer intercalado y respetando los límites de PCM, duración y cancelación.
El recorte heurístico de silencios se reserva para AAC: aplicarlo a ALAC o
PCM podría alterar los bordes de un loop. El reproductor sigue usando PCM
de 16 bits, incluso cuando la fuente tiene mayor profundidad.
