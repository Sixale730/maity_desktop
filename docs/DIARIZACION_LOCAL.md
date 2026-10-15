# Diarización local con sherpa-onnx

Implementación inicial, 2026-10-14. Windows x64, ejecución manual sobre una
grabación guardada y con transcripción local. No activa procesamiento automático.
La especificación original y los documentos previos están respaldados en
[Notion](https://app.notion.com/p/3f9c792cf444818fa266f54f45ea066d).

## Uso

En el detalle de una conversación con grabación local, abrir la transcripción,
descargar los modelos cuando se solicite y pulsar **Identificar hablantes**.
Elegir micrófono, sistema o ambos. Se pueden cancelar/reintentar trabajos,
renombrar hablantes y reproducir sus turnos. Reprocesar crea una generación nueva
y reinicia los nombres; el resultado anterior se conserva hasta publicar el nuevo.
Una conversación que solo existe en la nube no ofrece estos controles.

Al sincronizar y al abrir un enlace al detalle de la nube, la aplicación recupera
el ID local por la clave exacta de sincronización y la cuenta activa. Ese vínculo
permite mostrar **Hablantes** también después de terminar el análisis o reabrir
la conversación; no se deduce por el título ni por la hora de grabación.

Los hablantes se estiman por separado en cada canal. Un mismo número en dos
canales no identifica a la misma persona. Los intervalos ambiguos muestran una
atribución mixta o desconocida. Se conservan texto, tiempos, IDs y procedencia de
las filas originales. Los nombres y resultados no se sincronizan con la nube.

## Ejecución y persistencia

- `diarization-helper/`: ejecutable Rust aislado, C API de sherpa-onnx 1.13.8,
  ONNX Runtime 1.28.2 privado y CPU con dos hilos. No requiere Python en la aplicación.
- Agrupación automática con umbral 0,7. El manifiesto es la fuente de parámetros
  para la app y el helper; los resultados registran su configuración y motor.
- `frontend/src-tauri/src/audio/diarization/`: descarga verificada, scheduler,
  subprocessos, alineación temporal, comandos autenticados y repositorio SQLite.
- Modelos de segmentación pyannote 3.0 y embeddings ERes2Net, fijados por revisión,
  tamaño y SHA-256 en `diarization-helper/model-pack.json`; instalación atómica.
- Cada canal se decodifica a WAV mono 16 kHz conservando silencios y se agrupa
  completo, con límite de 90 minutos. Nunca se reinician IDs por ventanas de audio.
- La duración del resultado se valida contra las muestras PCM del WAV y entre
  canales. La duración declarada por MP4/AAC es solo una referencia previa para
  el límite y el tiempo máximo de ejecución; puede diferir por padding o marcas
  de tiempo. No se usa para descartar una inferencia válida.
- Los errores deterministas de validación del resultado terminan al primer
  intento y conservan su código. El usuario puede reintentar explícitamente;
  los fallos transitorios mantienen el máximo de tres intentos automáticos.
- SQLite incorpora tablas separadas de trabajos, resultados, hablantes, turnos y
  asignaciones. La publicación es transaccional y comprueba propietario,
  generación y huellas del audio y de la transcripción.
- Una asignación exige cobertura de voz de al menos 50%, participación del
  hablante principal de al menos 80% y de cada otro hablante de como máximo 20%.
  Las duraciones se calculan con uniones de intervalos para no duplicar solapes.
- ASR comparte un permiso exclusivo y tiene prioridad. Grabación, cambio de
  cuenta, presión de memoria, política de ausencia y borrado interrumpen el
  proceso. Un Job Object termina descendientes al cerrar la aplicación.
- Antes de cargar, se exige 1 GiB libre adicional al piso de memoria existente
  (mínimo 512 MiB). Es un presupuesto provisional sujeto a las mediciones largas.
- Los archivos temporales se eliminan al terminar; el siguiente arranque limpia
  directorios abandonados de trabajos. La retención ordinaria del audio conserva
  los resultados calculados; borrar la reunión elimina también su enriquecimiento.
- Los eventos tipados de estado invalidan las consultas de la cuenta/reunión
  correspondiente; el sondeo de estado persistido permite recuperar navegación
  y reinicios. La inferencia muestra actividad sin porcentajes inventados.

## Verificación y límites de lanzamiento

El [README del helper](../diarization-helper/README.md) registra un smoke real
con un clip público en inglés, silencio, rechazo de protocolo y terminación del
proceso. Incluye comandos reproducibles y un harness de benchmark de desarrollo.
Las pruebas de alineación y SQLite cubren solapes, aislamiento de cuentas,
generaciones y conservación del resultado anterior. Las de UI cubren controles,
reproducción y respuestas tardías después de cambiar de cuenta.

Regresión del 14 de octubre: un MP4 de 261,62 s declarados produjo 4.190.891
muestras mono a 16 kHz (261,9306875 s). La comparación anterior con tolerancia
de 0,1 s descartaba el resultado y repetía la inferencia tres veces (~100 s por
intento). Se cubren esta diferencia y el rechazo de canales PCM incompatibles.
La ejecución directa del helper sobre ese canal terminó en 113,57 s (RTF 0,434,
353 MiB de RSS máximo), con duración exacta y límites de turnos válidos. Devolvió
17 grupos y 53 turnos. El usuario confirmó que hablaron 3 personas: hay
fragmentación excesiva de hablantes, pendiente de ajustar y validar con
anotaciones. El éxito del protocolo no valida la calidad de la agrupación.
Esta corrección elimina trabajo repetido, pero no acelera la inferencia del modelo.

### Experimentos de rendimiento y agrupación (14 de octubre de 2026)

Pruebas secuenciales mediante la C API de sherpa-onnx 1.12.15 sobre el mismo
canal de micrófono de 261,9306875 s, en Windows x64, Ryzen 5 5600H (6 núcleos,
12 hilos) y 16 GiB de RAM. Una ejecución por configuración, sin controlar la
caché del sistema; tiempos de inferencia, excluyendo carga de modelos (<1 s).
El audio era un podcast con tres personas, sin intervalos anotados por persona.

| Embedding | Hilos | Agrupación | Inferencia | Grupos finales |
| --- | ---: | --- | ---: | ---: |
| ERes2Net | 1 | Automática, umbral 0,5 | 97,21 s | 17 |
| ERes2Net | 2 | Automática, umbral 0,5 | 66,81 s | 17 |
| ERes2Net | 2 | Número solicitado: 3 | 67,33 s | 3 |
| ERes2Net | 2 | Automática, umbral 0,8 | 58,44 s | 7 |
| NeMo TitaNet small | 1 | Automática, umbral 0,5 | 38,57 s | 14 |
| NeMo TitaNet small | 2 | Número solicitado: 3 | 31,40 s | 2 |

Con ERes2Net y umbral 0,5, dos hilos redujeron el tiempo de pared un 31,3% y
produjeron exactamente los mismos 53 turnos que un hilo. El tiempo acumulado
de CPU subió de 96,64 a 132,64 s (+37,3%); falta evaluar el consumo energético.
La mayor parte del tiempo corresponde a embeddings. No se atribuye la diferencia
de tiempo con umbral 0,8 al umbral: la agrupación final solo tarda milisegundos.

Solicitar tres grupos no demostró una separación correcta: con ERes2Net uno
solo contenía 0,42 s de voz; con TitaNet quedaron dos grupos y uno contenía
también solo 0,42 s. No se adopta TitaNet por velocidad ni se considera resuelta
la calidad por obtener el número esperado. Estas primeras pruebas conservaron
ERes2Net, un hilo y agrupación automática con umbral 0,5; el ajuste posterior
se documenta más abajo.

Siguiente validación: seis intervenciones de aproximadamente 20 s en orden
A → B → C → A → B → C, con tres voces distintas, sin música ni solapamientos,
anotando los intervalos reales. Si se reproduce un podcast, capturar el canal
de sistema. Comprobar tanto la separación entre personas como que cada persona
conserve su etiqueta al volver a hablar. Es una prueba diagnóstica; no sustituye
el corpus anotado requerido para lanzamiento.

El harness y los reportes de desarrollo están en `target/diarization-tuning/`
(ignorados por Git). El modelo alternativo se obtuvo del
[asset oficial de TitaNet small](https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/nemo_en_titanet_small.onnx),
SHA-256 `ad4a1802485d8b34c722d2a9d04249662f2ece5d28a7a039063ca22f515a789e`.
No se modificaron los modelos instalados ni el manifiesto de producción.

### Pruebas con referencias públicas (14 de octubre de 2026)

Se descargaron dos muestras para medir errores contra anotaciones, además del
podcast sin referencia. ERes2Net y el runtime instalado permanecen sin cambios.

- [Muestra de pyannote, 30 s](https://github.com/pyannote/pyannote-audio/tree/main/tutorials/assets):
  `sample.wav` y `sample.rttm`, dos hablantes. Uso diagnóstico local; no se
  redistribuye el audio ni se presupone que la licencia del código cubra el WAV.
- [AMI ES2005a, Mix-Headset](https://groups.inf.ed.ac.uk/ami/AMICorpusMirror/amicorpus/ES2005a/audio/ES2005a.Mix-Headset.wav):
  reunión en inglés; se evaluaron exactamente sus primeros 120 s, cuatro
  participantes, sin normalización ni remuestreo (PCM16 mono, 16 kHz).
  [Referencia RTTM](https://github.com/pyannote/AMI-diarization-setup/blob/main/only_words/rttms/train/ES2005a.rttm)
  derivada de anotaciones humanas, recortada al intervalo de evaluación.
  Corpus y anotaciones: [AMI Consortium, CC BY 4.0](https://groups.inf.ed.ac.uk/ami/corpus/license.shtml).

DER = (voz omitida + voz de más + confusión de hablante) / segundos de hablante
de referencia. Integración exacta de intervalos, correspondencia global óptima
de etiquetas (Hungarian), collar 0, solapamientos incluidos y todo el intervalo
evaluado, incluidos silencios. El denominador puede superar la duración del
audio por las voces simultáneas: 24,35 s en la muestra y 133,97 s en AMI.
Scorer local `target/diarization-tuning/score_rttm.py`: 10 fixtures aprobados
(permutación, omisiones, falsas alarmas, fragmentación, solapes y límites).

| Audio | Hilos | Agrupación | Inferencia | Grupos / reales | DER |
| --- | ---: | --- | ---: | ---: | ---: |
| Muestra 30 s | 1 | Auto 0,5 (anterior) | 13,37 s | 4 / 2 | 22,07% |
| Muestra 30 s | 2 | Auto 0,5 | 4,61 s | 4 / 2 | 22,07% |
| Muestra 30 s | 2 | Número solicitado: 2 | 4,90 s | 2 / 2 | 48,88% |
| AMI 120 s | 1 | Auto 0,5 (anterior) | 48,36 s | 10 / 4 | 29,62% |
| AMI 120 s | 2 | Auto 0,8 | 38,95 s | 8 / 4 | 17,86% |
| AMI 120 s | 2 | Número solicitado: 4 | 40,73 s | 4 / 4 | 13,16% |

Una ejecución por celda, con caché y carga del equipo no controladas; tiempos
excluyen la carga del modelo. En la muestra, pasar de uno a dos hilos con
umbral 0,5 conserva exactamente todos los turnos. Indicar el número real mejora
AMI, pero empeora la muestra corta: el conteo correcto no garantiza identidades
correctas. Estos datos exploratorios no son una evaluación independiente de
generalización y no validan conversaciones en español.

**Fallo nativo descubierto:** auto 0,8 en la muestra corta falló dos veces con
dos hilos y callback; también falló con un hilo y sin callback. Se observó un
acceso inválido a memoria durante inferencia. El control con un grupo solicitado,
un hilo y sin callback también falló. La dependencia 1.12.15 contiene
un defecto de límites en `TopkIndex` cuando la segmentación pide más hablantes
simultáneos que grupos disponibles, corregido upstream en
[PR #3628](https://github.com/k2-fsa/sherpa-onnx/pull/3628). Es una explicación
compatible con el fallo, aún sin pila nativa que pruebe la causa exacta local.
La actualización y repetición de estas muestras se documenta a continuación.

Archivos y reportes locales: `target/diarization-tuning/` (ignorados por Git).
Huellas SHA-256 para reproducir los datos descargados:

| Archivo | SHA-256 |
| --- | --- |
| `sample.wav` | `c319b4abca767b124e41432d364fd7df006cb26bb79d09326c487d606a134e6e` |
| `sample.rttm` | `d78fe62c69d8e6dcbb42c26adfce83faccb374c5a1e6d987fe37f85f1c173c87` |
| `ES2005a.Mix-Headset.wav` | `ac33e7b18ae72931e65dc279af4b129370ad62ca6ed64299b9e35f356e3f8ed8` |
| `ES2005a.rttm` | `ad3a2bab96682d204bb249a5f333c234ff6e6a681b4a2b43cba147455a9a8643` |
| `ami120.wav` (recorte local) | `cfe624d48af981fed45beedf6980d72df0e305edf663f65920102dfdbf039592` |

CALLHOME español, MOSLA español y RTVE quedaron como candidatos: sus fuentes
oficiales requieren acceso o solicitud de licencia. No se descargaron esos
corpus ni se usaron etiquetas automáticas como referencia humana.

### Ajuste aplicado: motor 1.13.8, dos hilos y umbral 0,7

Se mantiene el pack de pesos ERes2Net instalado. Sherpa 1.13.8 incorpora la
corrección de `TopkIndex`; el adaptador usa su nueva ABI (configuración de
80 bytes y segmentos de 16 bytes), ventana 0,1 y confianza desactivada.
El runtime privado es ONNX Runtime 1.28.2. Los hashes de archivos y avisos de
licencia están actualizados. DXGI se permite únicamente para ese DLL privado
verificado: la política de imports de Maity y la validación de CRT se conservan.

Comparación con el mismo motor 1.13.8 y dos hilos, DER con la metodología anterior:

| Audio | Auto 0,5 | Auto 0,7 elegido | Grupos antes → después / reales |
| --- | ---: | ---: | ---: |
| Muestra 30 s (ajuste) | 22,07% | 13,58% | 4 → 3 / 2 |
| AMI ES2005a 0–120 s (ajuste) | 29,62% | 21,94% | 10 → 8 / 4 |
| AMI ES2005a 120–240 s (validación reservada) | 45,33% | 24,86% | 12 → 9 / 4 |

La ventana reservada se eligió antes de medirla, pero pertenece a la misma
reunión y las mismas voces: no demuestra generalización a otras reuniones o
al español. Sigue habiendo fragmentación excesiva. No se fuerza el número de
hablantes ni se eliminan grupos cortos para aparentar el conteo esperado.
El umbral 0,6 mejoró la muestra corta, pero apenas AMI (29,31%); 0,8 fusionó
la muestra en una voz (52,16% de DER), aunque ya terminó sin fallo nativo.
El control con un único grupo y sin callback también terminó correctamente.

WeSpeaker ResNet34 se evaluó solo a umbrales no calibrados 0,5 y 0,7: ambos
fusionaron la muestra corta (52,16%). No se cambia de embedding por esos datos;
no son una evaluación completa del modelo alternativo. Los resultados de las
12 ejecuciones, parámetros, hashes y limitaciones quedan en
[`tuning-measurement.json`](../diarization-helper/tuning-measurement.json).
Los tiempos son exploratorios, con carga de fondo no controlada; no se atribuye
al umbral una mejora de velocidad.

La app envía los parámetros del manifiesto y el helper usa sus hilos validados.
El marcador de instalación ahora identifica los pesos, separado de la
configuración de inferencia; los modelos existentes se reconocen tras verificar
sus hashes, sin descargarlos de nuevo. Los trabajos de una versión anterior se
detienen con `stale_config`: un reintento explícito crea otra generación y el
resultado previo se conserva hasta completar el nuevo.

Comprobación con el helper final empaquetado, después del build: la muestra
de 30 s terminó en 6,37 s y sus turnos coinciden exactamente con el harness.
Silencio y rechazo de protocolo pasaron; cancelación y recolección del proceso
en 8 ms. El podcast original de 261,93 s terminó en 82,73 s (RTF 0,316, RSS
máximo del helper 332 MiB), con 8 grupos frente a los 17 anteriores. Sigue por
encima de las tres personas reportadas; sin anotaciones no se calcula DER ni
se considera resuelta esa grabación. Son mediciones únicas, no controladas
por temperatura o caché. La copia WAV temporal del podcast se eliminó.

### Stress de 60 y 90 minutos (2026-10-15): no cabe en equipos de 8 GiB

Fixture: las cuatro sesiones AMI ES2005a–d concatenadas (mismas cuatro voces,
inglés), mono 16 kHz, cortadas a 3600 s y 5400 s con su RTTM desplazado.
Helper empaquetado, petición de producción (un canal, parámetros del
manifiesto), memoria muestreada cada segundo. La corrida de 90 min se hizo con
un Job Object que limita el commit del proceso a 4096 MiB, para no paginar la
máquina de desarrollo (había 3,2–4,4 GiB libres con otras apps abiertas).

| Audio | Resultado | Tiempo (RTF) | Pico WS / privado | Libre mín. del sistema | Grupos / reales | DER |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 60 min | Termina | 1005 s (0,279) | 2873 / 2966 MiB | 494 MiB | 130 / 4 | 51,29% |
| 90 min, tope 4 GiB | Cae en el clustering (`0xC0000409`) | 1502 s perdidos | 3848 / 4096 MiB (tope) | 658 MiB | — | — |

- La memoria es plana durante segmentación y embeddings (~590 MiB a 60 min,
  ~720 MiB a 90 min) y se dispara solo en los últimos segundos: el clustering
  aglomerativo crece aproximadamente con el cuadrado de la duración. A 90 min
  pide más de 4 GiB; no se midió el pico sin tope.
- Un fallo de asignación en el helper no produce `error_code`: el proceso nativo
  termina con fast-fail. La app lo registra como `helper_failed`, que se
  reintenta hasta tres veces; `memory_gate` solo exige ~1,5 GiB libres antes de
  cargar, sin considerar la duración. En un equipo de 8 GiB una grabación larga
  puede consumir tres corridas de ~25 min que terminan en la misma caída.
- La calidad empeora con la longitud: 130 grupos para 4 personas y 51,29% de
  DER, contra 21,94% en los primeros 120 s de la misma reunión.
- El tiempo sí cabe en esta CPU: dos canales a RTF 0,28 usan ~56% del
  presupuesto `max(duración, 120 s)` del trabajo; una CPU ~1,8× más lenta
  llegaría a `watchdog_timeout`.

Conclusión: con el diseño actual (un helper por canal sobre la grabación
completa) la diarización no es apta para grabaciones largas ni para equipos
de 8 GiB. Hace falta limitar la duración por invocación (ventanas con
vinculación de hablantes entre ventanas) o un límite de duración explícito con
motivo no reintentable antes de habilitarla de forma general.

Una corrida por longitud, con carga de fondo no controlada. Mediciones,
curvas de memoria y hashes: [`stress-measurement.json`](../diarization-helper/stress-measurement.json).
Scripts y audio en `target/diarization-tuning/long/` (ignorados por Git).

Verificación local: 646 pruebas del frontend, 31 pruebas Rust de diarización
dentro de la aplicación y 5 pruebas del helper aprobadas. El build integrado de
Tauri en modo CPU/debug generó MSI/NSIS y pasó los controles de dependencias,
presupuesto de bundles y arranque. Es un build de desarrollo sin firma de release.
Comandos para reproducir desde la raíz:

```powershell
cargo test -p maity-desktop --lib audio::diarization -- --test-threads=1
cargo test --manifest-path diarization-helper/Cargo.toml --locked
cd frontend
$env:TAURI_GPU_FEATURE='none'
pnpm.cmd run tauri:build:debug
```

**Pendiente antes de validar un lanzamiento general:** corpus anotado de español
(20 clips / 60 minutos), DER, precisión y cobertura de atribución, corregir
la memoria y la fragmentación en grabaciones largas (el stress de 60/90 minutos
falló, ver arriba), memoria total en equipos de 8 GiB y prueba de instalación
limpia NSIS/MSIX. El smoke corto no demuestra esos objetivos. La calidad del embedding
entrenado en chino para conversaciones en español requiere esa evaluación.

Los pesos no se distribuyen con el instalador; se descargan una vez y la
inferencia posterior puede funcionar sin conexión. Licencias, procedencia y
avisos redistribuibles están en `diarization-helper/licenses/` y sus manifiestos.
