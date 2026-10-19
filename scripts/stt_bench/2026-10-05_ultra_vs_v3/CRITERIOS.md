# P1 — criterios fijados antes de ver resultados

Escrito el 2026-10-05, antes de correr cualquier celda de la matriz. No se ajustan después.

**Pregunta:** ¿Ultra (moondream/parakeet-ultra) pasa a la siguiente etapa (P2 set propio y P3 RAM/arranque en Windows) como reemplazo de Parakeet TDT 0.6b v3 int8?

## Comprobación del arnés (antes de la matriz)

- v3 int8 de producción, FLEURS `es_419` test completo (908 audios), sin compuerta ni troceo (audio entero al modelo, normalización de pico), decoder actual.
- Pasa si el WER queda entre **2.45 % y 4.45 %** (±1 punto de la cifra de NVIDIA, 3.45 %, que es de precisión completa y con otra normalización; la ficha de Ultra reporta 3.12 % para v3 con la normalización del Open ASR Leaderboard).
- Si no pasa: se revisa arnés y normalización antes de seguir.

## Ultra

Ultra pasa a la siguiente etapa solo si se cumplen las dos:

1. **Mejora ≥ 10 % relativo** el WER de v3 int8 (ambos int8, decoder actual, camino de la app con compuerta y troceo), con un IC 95 % por bootstrap de la diferencia que no cruza cero (ver nota).
2. **No empeora con ruido:** en ninguna condición con ruido (10 dB y 5 dB, original y AAC) de ningún conjunto, la diferencia Ultra − v3 tiene un IC 95 % entero por encima de cero.

Nota sobre (1), fijada también ahora: el texto del pedido dice "mejora al menos 10 % relativo con un intervalo de confianza que no cruce cero". Se aplica así: la **estimación puntual** de la mejora relativa es ≥ 10 % **y** el IC 95 % de la diferencia (Ultra − v3) no cruza cero (queda entero por debajo de cero). Se reporta además si el IC entero queda por debajo de −10 %, como dato, sin que cambie el veredicto.

Dónde se evalúa (1): en el agregado de las celdas **limpias** (original y AAC) de los tres conjuntos de frases (FLEURS, CIEMPIESS, Common Voice México), cada conjunto con el mismo peso (promedio de los WER relativos por conjunto), y también por conjunto. Si el agregado pasa pero CIEMPIESS (el más parecido a nuestro uso) no mejora con IC que no cruce cero, se dice explícitamente.

Bootstrap: 2000 remuestreos por audio (pareado: mismo audio para los dos modelos), WER = errores / palabras de referencia del remuestreo. Semilla fija.

## Decoder TDT (tope 10)

Se recomienda solo si, sobre v3 int8, contra el decoder actual:
1. **No empeora el WER:** en ninguna celda el IC 95 % de (TDT − actual) queda entero por encima de cero, y la diferencia agregada no es positiva con IC fuera de cero.
2. **Reduce repeticiones:** el porcentaje de audios con una palabra repetida 3 o más veces seguidas (salida cruda del decoder, antes de `clean_transcription`) baja en el agregado.

## Normalización (igual para referencia e hipótesis)

NFC, minúsculas, `%` → "por ciento", números en cifras a palabras en español, se quita toda puntuación y símbolo, se conservan acentos, ñ y ü, espacios colapsados (`common.py::normalize`). La hipótesis principal es la salida de la app (después de `clean_transcription`).

## Lo que no decide P1

RAM, tiempo de arranque y rendimiento: se miden en Windows x86 (P3). Lo que se anote aquí de tiempo es "solo referencia" (Mac mini M4).
