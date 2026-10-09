# Set Maity v1

Dataset fijo del banco de STT para medir cambios que alteran qué audio se transcribe o qué texto sale: el detector de voz del lote, el modelo, el decoder. Se definió el 2026-10-08 para CM-1 (Silero en el lote) y queda como base de los experimentos siguientes (P1, P2, P8 de `docs/BENCHMARKS_STT.md`).

## Qué es

Siete sesiones armadas con audio público cuya transcripción ya viene verificada a mano por los autores de cada dataset. Cada sesión imita una grabación de Maity: `audio.mp4` estéreo (L = micrófono / usuario, R = sistema / interlocutor) codificado como la app (48 kHz, AAC-LC 64k, `encode.rs`). Junto a cada una va `truth.json` con, por canal, cada enunciado colocado: segundo de inicio y fin, texto de referencia, hablante y fuente.

Como las sesiones se arman pegando enunciados con silencios y ruido de duración conocida, la verdad es exacta en dos sentidos:

- **Qué se dijo**: el texto del dataset, verificado a mano.
- **Dónde hay voz**: los límites de cada enunciado, recortados a la voz (35 dB bajo el pico). El ruido de fondo, la charla de cafetería y la voz cantada NO cuentan como voz.

| Sesión | Qué prueba | Min | Construcción |
|---|---|---|---|
| S01_llamada | Voz en los dos canales | 8 | 2 hablantes CIEMPIESS (F, M) alternando turnos; A en L con oficina a −30 dB, B en R filtrado a banda telefónica 300–3400 Hz |
| S02_junta_presencial | Varias personas en un micrófono | 8 | 4 hablantes en L a 0/−5/−10/−14 dB con reverberación sintética (RT60 0.3–0.6 s) y ruido de sala de juntas (DEMAND OMEETING) a −20 dB |
| S03_silencios_largos | Jornada casi sin voz | 8 | 1 hablante en L, 1–2 frases cada 25–75 s, oficina (DEMAND OOFFICE) a −15 dB todo el tiempo |
| S04_voz_baja | Voz baja o lejos | 6 | 1 hablante a −18 dB, oficina a SNR ~5 dB |
| S05_oficina_ruidosa | Ruido con charla de fondo | 8 | 2 hablantes en L, cafetería (DEMAND PCAFETER) a SNR 5 dB |
| S06_musica_fondo | Música del sistema | 8 | Música MUSAN (alternando pistas con y sin voz cantada) en R todo el tiempo y su eco a −20 dB en L; 1 hablante en L cada 3–20 s |
| S07_lectura_fleurs | Lectura limpia; control del arnés | 9 | Frases FLEURS es_419 test en L con 0.5–2 s entre frases |

Niveles: la voz "normal" va a −23 dBFS de RMS activo; los dB de la tabla son relativos a eso. Los canales sin contenido quedan en silencio digital, como el loopback del sistema cuando no suena nada.

## Fuentes

| Fuente | Qué se usa | Licencia | Cómo se baja |
|---|---|---|---|
| [CIEMPIESS Test](https://huggingface.co/datasets/ciempiess/ciempiess_test) (UNAM) | Radio mexicana espontánea, 20 hablantes, texto verificado a mano en 2022 | CC BY-SA 4.0 | Hugging Face, `corpus/speech/test.tar.gz` |
| [FLEURS](https://huggingface.co/datasets/google/fleurs) `es_419` test (Google) | Frases leídas, español latinoamericano | CC BY 4.0 | Hugging Face, parquet del test |
| [DEMAND](https://zenodo.org/records/1227121) | Ruido real: OOFFICE, PCAFETER, OMEETING (canal 1, 16 kHz) | CC BY-SA 3.0 | Zenodo |
| [MUSAN](https://openslr.org/17/) | Primeras 40 pistas de `music/fma` (anotación de voz cantada del espejo de Hugging Face) | CC BY 4.0, solo contenido con uso comercial | Streaming del tar de OpenSLR, se corta al juntar las pistas |

Descartados y por qué: CALLHOME/Fisher Spanish (de pago, LDC); VoxPopuli español (licencia no comercial); CallFriend Spanish de TalkBank (licencia y canales sin verificar; candidato para v2); Common Voice habla espontánea (no se confirmó que traiga español).

## Cómo se genera

```
python scripts/stt_bench/datasets/set_maity_v1/build.py
```

Necesita `numpy scipy soundfile pyarrow huggingface_hub requests` y el ffmpeg bundleado (`frontend/src-tauri/binaries/`). Baja ~1.7 GB a `scripts/stt_bench/data/sources/` y escribe las sesiones en `scripts/stt_bench/data/set_maity_v1/`; nada de eso entra a git. Es determinista (semilla `20261008`): `manifest.csv` guarda el SHA-256 del PCM de cada sesión antes de codificar, para comprobar que una corrida usó exactamente el mismo audio. El AAC puede variar entre versiones de ffmpeg; el PCM no.

## Límites

- Es audio armado. La radio de CIEMPIESS está grabada con buen micrófono y los turnos no se enciman; una junta real con eco y gente hablando encima es más difícil. Sirve para comparar configuraciones entre sí, no para prometer un WER de producción.
- La verdad de "dónde hay voz" usa los límites del enunciado recortado. Las pausas cortas dentro de un enunciado cuentan como voz.
- Un modelo pudo haber visto CIEMPIESS o FLEURS al entrenar. Una mejora sobre este set puede ser mayor que la que se verá en audio propio.
- No hay juntas presenciales reales en español con un solo micrófono en ningún dataset público. Eso solo lo cubre un set propio (P2).
