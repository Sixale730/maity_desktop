# Set Maity v2

El Set Maity v1 ampliado para decidir con intervalos de confianza. Se definió el 2026-10-09 para P11 (variantes de Silero en el lote) y desde entonces es el dataset por defecto del banco de STT. El v1 (`../set_maity_v1/`) se queda tal cual.

Mismo formato que el v1: por sesión, `audio.mp4` estéreo (L = micrófono / usuario, R = sistema / interlocutor) codificado como la app (48 kHz, AAC-LC 64k) y `truth.json` con la verdad por canal (qué se dijo y en qué segundo hay voz). `truth.json` trae además `category` (la letra de la sesión).

## Qué agrega sobre el v1

- **3 versiones de cada tipo de sesión**, con hablantes, ruidos y semillas distintas. El v1 tenía una sola muestra por tipo; con 3 se calcula un intervalo de confianza por categoría.
- **Cuarto callado (G) y micrófono casi mudo (G4).** Es el caso que rompió a Silero en una jornada real (CM-1) y que el v1 no reproducía. Las jornadas reales de la PC de desarrollo tienen el piso del micrófono entre −110 y −180 dBFS, así que G4 va a −120 dBFS.
- **Micrófono casero (H)** con Common Voice 17.0 es, acento México.
- **Junta con turnos encimados** (25 % de los turnos arrancan encima del anterior).
- **Ruido MUSAN** a 10 y 5 dB, como P1, además de DEMAND.
- **Una jornada larga de 45 min** (J) por bloques: callado, llamada, callado, junta, música, callado.

## Sesiones (27, 4.07 h)

| Tipo | Sesiones | Min c/u | Qué prueba |
|---|---|---|---|
| A | A1–A3 | 8 | Llamada: voz en los dos canales; el remoto en banda telefónica |
| B | B1–B3 | 8 | Junta presencial: 4 hablantes a 0/−5/−10/−14 dB, sala, turnos encimados |
| C | C1–C3 | 8 | Frases sueltas cada 25–75 s con ruido de oficina a −15 dB |
| D | D1–D3 | 6 | Voz a −18 dB con SNR ~5 dB |
| E | E1–E3 | 6 | 2 hablantes con cafetería DEMAND a 5 dB, MUSAN a 10 dB y MUSAN a 5 dB |
| F | F1–F3 | 8 | Música (con y sin voz cantada) en el sistema y su eco en el micrófono |
| G | G1–G4 | 10 | Cuarto callado: ruido rosa a −58 dBFS, oficina a −60, rosa + zumbido de 60 Hz a −62, y micrófono casi mudo a −120 |
| H | H1–H3 | 6 | Common Voice México: voces y micrófonos caseros |
| I | I1 | 9 | FLEURS es_419 leído (control del arnés, comparable con P1) |
| J | J1 | 45 | Jornada larga por bloques |

El detalle (segundos de voz por canal, palabras de referencia, hash del PCM) está en `manifest.csv`.

## Fuentes

Las del v1 (CIEMPIESS Test, FLEURS es_419, DEMAND, música de MUSAN; ver `../set_maity_v1/README.md`) más:

| Fuente | Qué se usa | Licencia | Cómo se baja |
|---|---|---|---|
| Common Voice 17.0 es test, acento México | Frases leídas con micrófonos caseros (espejo de terceros `fsicoli/common_voice_17_0`, el mismo que usó P1; Mozilla Data Collective exige cuenta) | CC0 | Hugging Face, `audio/es/test/es_test_0.tar` + `transcript/es/test.tsv` |
| MUSAN `noise/free-sound` | 8 ruidos elegidos por semilla | CC BY 4.0 | Espejo `FluidInference/musan`, archivo por archivo |

## Cómo se genera

```
python scripts/stt_bench/datasets/set_maity_v2/build.py
```

Reusa las piezas del v1 (`../set_maity_v1/build.py`) y las mismas dependencias. Determinista (semilla `20261009`); G4 se agregó al final para no mover la semilla de las demás sesiones. Baja lo que falte a `scripts/stt_bench/data/sources/` y escribe en `scripts/stt_bench/data/set_maity_v2/`; nada de eso entra a git.

## Límites conocidos

- Igual que el v1: es audio armado, sirve para comparar configuraciones entre sí.
- **La verdad de H (Common Voice) y de I (FLEURS) es floja en "dónde hay voz":** el recorte a −35 dB del pico deja silencio dentro del enunciado, así que ningún detector llega al 97 % de recall ahí (en P11, la compuerta de energía da 0.89 en H). No usar esas dos categorías para criterios de recall sin recortar mejor sus referencias.
- G1–G3 (−58 a −62 dBFS) son más ruidosas que un cuarto callado real; G4 cubre el caso de las jornadas reales.
