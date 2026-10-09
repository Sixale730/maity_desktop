# Jornadas reales de P11

Grabaciones de la PC de desarrollo copiadas a `scripts/stt_bench/data/real/` (fuera de git). Elegidas el 2026-10-09 por actividad de canal y piso de ruido, medidos sobre el audio entero a 8 kHz en ventanas de 100 ms. No se escuchó el contenido ni se reporta.

- **Activo:** porcentaje de ventanas por encima de −40 dBFS.
- **Piso:** percentil 10 del nivel del micrófono.

| Id | Min | Micrófono activo | Sistema activo | Piso del micrófono | Por qué |
|---|---|---|---|---|---|
| R1_sistema_llamada | 19.1 | 6 % | 19 % | −123 dBFS | Sistema con voz, micrófono poco (también en CM-1) |
| R2_reunion_presencial | 13.1 | 73 % | 0 % | −95 dBFS | Reunión con micrófono denso (también en CM-1) |
| R3_silencios_largos | 59.0 | 1 % | 0 % | −177 dBFS | Micrófono casi mudo; la que rompió a Silero en CM-1 |
| R4_sistema_medios_largo | 56.5 | 1 % | 76 % | −170 dBFS | Una hora de audio del sistema (medios) con micrófono mudo |
| R5_dos_canales_largo | 61.4 | 42 % | 50 % | −180 dBFS | Voz en los dos canales durante una hora |
| R6_dos_canales_denso | 20.7 | 82 % | 87 % | −69 dBFS | Los dos canales llenos |
| R7_mixto_con_silencios | 28.9 | 39 % | 1 % | −147 dBFS | Micrófono con voz y tramos callados |
| R8_microfono_medio | 18.2 | 41 % | 0 % | −108 dBFS | Micrófono a medias |
| R9_microfono_mudo | 18.2 | 3 % | 0 % | −180 dBFS | Segunda jornada casi muda, para no depender solo de R3 |

**Hallazgo de la selección:** en 7 de las 9 el piso del micrófono está entre −110 y −180 dBFS, prácticamente silencio digital. El "cuarto callado" del Set v2 (G1–G3, −58 a −62 dBFS) es mucho más ruidoso que eso; por eso se agregó G4 a −120 dBFS.

Todas las del 2026-09-10 son del día piloto en que el contenido fueron podcasts (`PLAN_MIGRACION_LOTE.md`): cuentan como audio del sistema con voz, no como reunión.
