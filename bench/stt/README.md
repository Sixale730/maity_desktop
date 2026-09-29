# Banco STT: Parakeet Ultra y Redux contra v3-int8 (sep-2026)

Dos experimentos para decidir el motor de transcripción por lote con evidencia de audio
LATAM real, no con benchmarks de FLEURS.

- **Exp 1. Ultra-int8 contra v3-int8 como default.** Se cambia el default si Ultra-int8 mejora
  el WER en español **≥10 % relativo** y no crece en RAM ni en arranque.
- **Exp 2. Redux como tier de bajo consumo.** No se decide por el WER promedio. Se decide por
  si su degradación con ruido y crosstalk contamina la atribución usuario/interlocutor
  y los índices que salen del transcript.

Todo corre **fuera de la app** y con el mismo runtime: ORT 1.22.1, que es lo que enlaza
`ort 2.0.0-rc.10`, más las opciones de sesión de `onnx_providers.rs` y el mismo camino de lote
(compuerta → chunker → greedy → limpieza). El ganador queda en el layout que ya lee
`parakeet_engine`, listo para `manifest.rs`.

## Lo que el plan original daba por hecho y no aplica

| Supuesto | Realidad en el código |
|---|---|
| "Exportar Ultra con el mismo pipeline que v3" | Maity **no exporta** v3: descarga el export de `istupakov/parakeet-tdt-0.6b-v3-onnx` (NeMo → ONNX + `quantize_dynamic` QUInt8 por tensor). El "mismo pipeline" se reconstruyó aquí desde el checkpoint transformers y se validó exportando v3 por la misma ruta (§ Validación). |
| Bundle `mldecode/…-ultra-int8` como punto de partida | Formato sherpa-onnx (encoder/decoder/joiner separados, encoder de 640 con el projector adentro, sin `nemo128`). La app no usa sherpa-onnx: no se puede cambiar directo. |
| Montar Redux sobre sherpa-onnx 1.13.8 | Mismo problema de layout. Redux se exporta aquí desde sus pesos ternarios (desempaquetado exacto) a 4 bits `MatMulNBits` con bloque 128 = grupo ternario, **sin pérdida**. |
| "Ojo con el límite de 30 s de su VAD interna" | La VAD vive en Photon (`vad_head`) y no viaja en el ONNX. El lote ya trocea en 10-30 s (`batch/chunker.rs`, con test de ≤30 s). No aplica. |
| Redux = 178 MB contra ~600 MB | 178 MB es el safetensors ternario. En ONNX el encoder va en bloques de 4 bits y decoder/joint en int8. El tamaño real se mide (§ Resultados). El v3-int8 de hoy son 671 MB en disco. |
| El ruido "rompe la separación de interlocutor" | La separación es por **canal estéreo** (L = micrófono, R = sistema) y el lote transcribe cada canal por separado. Lo que sí puede pasar es que la voz del interlocutor se cuele al micrófono por las bocinas y el modelo la transcriba como si fuera del usuario. Eso se mide como *palabras fantasma en L* y *error del reparto de habla*. |

## Hallazgos colaterales (fuera del alcance, anotados para decidir aparte)

1. **La app decodifica el TDT como si fuera RNN-T.** `parakeet_engine/model.rs::decode_sequence`
   descarta la cabeza de duraciones (`output[vocab_size..]`) y avanza 1 frame por blank. El
   banco mide los dos decodificadores (`--decoder app|tdt`): si `tdt` gana, es una mejora gratis
   sin cambiar de modelo.
2. **Deriva al inglés.** v3 infiere el idioma y en LATAM a veces "traduce" tramos enteros al
   inglés (auditoría jul-2026, causa #1). En el piloto, el fp32 lo hace en muchos más chunks
   que el int8: el idioma es inestable ante pequeñas diferencias numéricas. `score.py` lo reporta
   (`→inglés`, % de chunks en inglés con referencia en español).

## Validación del pipeline de export (piloto, 230 chunks / 0.9 h, 4 grabaciones)

| Sistema | Carga | Pico RAM (modelo) | RTF | Disco |
|---|---|---|---|---|
| v3-int8 (istupakov, producción) | 3.04 s | 869 MB | 0.094 | 671 MB |
| v3-hf-int8 (nuestro export) | 2.87 s | 831 MB | 0.101 | 630 MB |
| v3-hf-fp32 | 6.51 s | 2609 MB | 0.119 | ~2.4 GB |

- Mismos ops cuantizados (223 DynamicQuantizeLinear / 77 ConvInteger / 217 MatMulInteger).
  Los 41 MB de diferencia son la tabla de posiciones: NeMo la guarda como constante y
  transformers la calcula con Sin/Cos.
- Entre los dos int8 hay ~6 % de palabras distintas, y ambos quedan a ~34 % del fp32 (que se va
  al inglés en tramos donde los int8 no). **La paridad real se decide con el oro:** `v3-int8` y
  `v3-hf-int8` corren los dos. Si empatan dentro del IC, el export queda validado y Ultra se
  compara contra ambos.

## Datos

- Grabaciones de Maity (`Music/maity-recordings/*/audio.mp4`, estéreo L/R). **Nunca se
  commitean**: `data/`, `models/` y `out/` están en `.gitignore`. El banco y la corrección
  corren solo en local.
- **Oro (decide):** ~45 min corregidos a mano, estratificados en 4 estratos
  ({limpio, difícil} × {L, R}), round-robin entre grabaciones. El borrador es la salida de
  `v3-int8`. Eso sesga la referencia a favor del incumbente, y es a propósito: Ultra y Redux
  tienen que ganarle igual (sesgo conservador).
- **Plata (tendencia):** el resto, con referencia automática (`--ref silver:<sistema>`).
  Sirve para RTF/RAM y para ver la dirección, **nunca para el corte**.

### Reglas de transcripción del oro

- Canal **L**: solo lo que dice el usuario. La voz del interlocutor que se oye por las bocinas
  **no** se escribe (es la fuga que mide el Exp 2).
- Canal **R**: todo lo que se oye.
- Literal: muletillas incluidas, números como se dicen, sin corregir la gramática. Palabra
  ininteligible: `[?]`.
- Chunk inservible o que **no es llamada** (video, podcast, música): bucket `unusable`, queda fuera.

## Cortes (fijados ANTES de ver datos; constantes en `score.py`)

**Exp 1: se cambia el default a Ultra-int8 si se cumplen las tres:**
- ΔWER relativo ≤ −10 % contra `v3-int8` en todo el oro (se reporta el IC 95 % por bootstrap
  de grabaciones; si el IC cruza −10 %, se reporta como "no concluyente" y se amplía el oro).
- Pico de RAM del modelo ≤ +5 % (tolerancia al ruido de medición; mediana de 3 corridas).
- Carga ≤ +10 %.

**Exp 2: Redux "rompe" si en el bucket con ruido/crosstalk pasa cualquiera de estas:**
- El error del reparto de habla (MAE de % de palabras del usuario por grabación) sube
  **> 2 pp** sobre v3-int8.
- Las palabras fantasma en L (chunks cuya referencia de usuario está vacía) suben **> 25 %**
  relativo.

Si rompe: Redux solo para máquinas con poca RAM, con aviso de calidad degradada. Si no rompe:
candidato a perfil de instalación liviano.

*Propuesta de umbrales: confirmarlos antes de correr el oro.*

**Buckets automáticos** (`score.py`): `noisy` si SNR < 15 dB, overlap > 0.2, o (L y
correlación de envolvente con R > 0.5). El humano puede fijar el bucket en el oro.

## Pasos

```bash
# 0. entornos (una vez)
uv venv --python 3.12 .venv        && uv pip install --python .venv/Scripts/python.exe onnxruntime==1.22.1 onnx numpy scipy soundfile jiwer psutil
uv venv --python 3.12 .venv-export && uv pip install --python .venv-export/Scripts/python.exe --index-url https://download.pytorch.org/whl/cpu torch \
   && uv pip install --python .venv-export/Scripts/python.exe transformers==5.17.0 safetensors onnx onnxscript onnxruntime==1.22.1 numpy huggingface_hub

# 1. modelos (revisiones fijadas en models/hf/revisions.json)
.venv-export/Scripts/python.exe export/download.py
REF="$APPDATA/com.maity.ai/models/parakeet/parakeet-tdt-0.6b-v3-int8"
.venv-export/Scripts/python.exe export/to_istupakov.py --hf models/hf/v3    --out models/onnx/v3-hf --ref-dir "$REF"
.venv-export/Scripts/python.exe export/to_istupakov.py --hf models/hf/ultra --out models/onnx/ultra --ref-dir "$REF"
.venv-export/Scripts/python.exe export/to_istupakov.py --hf models/hf/redux --out models/onnx/redux --ref-dir "$REF" --quant nbits4

# 2. set: lista de audio.mp4 (llamadas reales), ~3 h de voz en total
.venv/Scripts/python.exe prepare_set.py --recordings recs.txt --gold-min 45

# 3. borrador + corrección humana del oro (localhost)
.venv/Scripts/python.exe run_model.py --system v3-int8 --model-dir "$REF"
.venv/Scripts/python.exe label_server.py --draft v3-int8

# 4. corridas (de a una, máquina en reposo; repetir 3x para RAM/arranque)
.venv/Scripts/python.exe run_model.py --system v3-hf-int8   --model-dir models/onnx/v3-hf
.venv/Scripts/python.exe run_model.py --system ultra-int8   --model-dir models/onnx/ultra
.venv/Scripts/python.exe run_model.py --system redux-nbits4 --model-dir models/onnx/redux
.venv/Scripts/python.exe run_model.py --system v3-int8-tdt  --model-dir "$REF" --decoder tdt

# 5. decisión
.venv/Scripts/python.exe score.py --ref gold --systems v3-int8 v3-hf-int8 ultra-int8 redux-nbits4 v3-int8-tdt
```

## Archivos

| Archivo | Qué hace |
|---|---|
| `pipeline.py` | Port 1:1 del lote: decode por canal (ffmpeg), compuerta de energía, chunker, espacios entre tokens, limpieza de texto |
| `engine.py` | Motor ORT en layout istupakov, con las opciones de sesión de la app y los decodificadores `app` y `tdt` |
| `export/to_istupakov.py` | transformers `ParakeetForTDT` → layout de la app. Desempaqueta Redux ternario y cuantiza (`int8` = receta istupakov, `nbits4` = MatMulNBits) |
| `prepare_set.py` | Chunks + señales de ruido/crosstalk + selección estratificada del oro |
| `run_model.py` | Un modelo por proceso: carga, pico de RAM, RTF, hipótesis |
| `label_server.py` | Corrección del oro en `127.0.0.1:8765` |
| `score.py` | WER por canal/bucket, bootstrap por grabación, fantasmas, reparto de habla, deriva al inglés, cortes |
| `diff_systems.py` | Chunks donde dos sistemas más difieren, lado a lado |
