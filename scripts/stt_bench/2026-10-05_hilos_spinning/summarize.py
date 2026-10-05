"""Agrega results_{A,B,C,D}.jsonl -> mediana y rango por celda. Escribe
results_summary.json y results_all.csv. Borra el audio temporal y derivados."""
import csv
import json
import os
import statistics as st
import sys

B = os.path.dirname(os.path.abspath(__file__))


def load(name):
    p = os.path.join(B, name)
    return [json.loads(l) for l in open(p, encoding="utf-8")] if os.path.exists(p) else []


def agg(rows, keyf, fields):
    groups = {}
    for r in rows:
        groups.setdefault(keyf(r), []).append(r)
    out = []
    for k, rs in groups.items():
        o = {"celda": k, "n": len(rs)}
        for f in fields:
            v = [r[f] for r in rs if r.get(f) is not None]
            if v:
                o[f] = {"med": round(st.median(v), 4), "min": min(v), "max": max(v)}
        out.append(o)
    return out


def show(title, rows, fields):
    print("\n== " + title)
    for o in rows:
        parts = [f"{o['celda']} (n={o['n']})"]
        for f in fields:
            if f in o:
                d = o[f]
                parts.append(f"{f}={d['med']} [{d['min']}-{d['max']}]")
        print(" | ".join(parts))


A = [r for r in load("results_A.jsonl") if r["part"] == "A"]
Bm = load("results_B.jsonl")
C = load("results_C.jsonl")
D = load("results_D.jsonl")

fa = ["wall_s", "cpu_s", "cpu_pct", "rtf", "prep_wall_s", "enc_wall_s", "bg_cores", "enc_build_s"]
sa = agg(A, lambda r: f"enc={r['enc_threads']}T spin={'on' if r['spin'] else 'off'}", fa)
show("A encoder+preprocessor", sa, fa)

fb = ["wall_s", "cpu_s", "cpu_pct", "rtf", "calls", "tokens", "ort_run_s", "ms_por_llamada", "bg_cores"]
sb = agg([r for r in Bm if r["part"] == "B"],
         lambda r: f"{r['algo']} dec={r['dec_threads']}T spin={'on' if r['spin'] else 'off'}", fb)
show("B decode aislado", sb, fb)

fc = ["wall_s", "cpu_s", "cpu_pct", "rtf", "prep_wall_s", "enc_wall_s", "dec_wall_s",
      "prep_cpu_s", "enc_cpu_s", "dec_cpu_s", "dec_frac_wall_pct", "calls", "tokens", "build3_s", "bg_cores"]
sc = agg([r for r in C if r["part"] == "C"], lambda r: r["config"], fc)
show("C pipeline completo", sc, fc)

fd = ["carga_total_s", "carga_encoder_s", "carga_decoder_s", "carga_nemo_s", "carga_cpu_s",
      "rss_antes_mb", "rss_pico_carga_mb", "peak_wset_os_tras_carga_mb", "rss_estable_cargado_mb",
      "rss_pico_inferencia_mb", "peak_wset_os_mb", "rss_tras_destruir_0s_mb", "rss_tras_destruir_30s_mb",
      "priv_antes_mb", "priv_estable_cargado_mb", "priv_pico_inferencia_mb", "priv_tras_destruir_30s_mb",
      "inferencia_pared_s", "inferencia_cpu_s"]
Dw = [r for r in D if r["etiqueta"].startswith("caliente_") and r["inferencia_chunks"] == 6]
sd = agg(Dw, lambda r: r["config"] + " caliente", fd)
sd += agg([r for r in D if r["etiqueta"] == "frio_primera"], lambda r: r["config"] + " primera(cache ya caliente)", fd)
sd += agg([r for r in D if r["etiqueta"] == "caliente_pico_carga"], lambda r: r["config"] + " pico_carga(2 chunks)", fd)
show("D carga y memoria", sd, fd)

texto = [r for r in Bm + C if r["part"].endswith("_texto")]
disk = json.load(open(os.path.join(B, "results_disk.json"))) if os.path.exists(os.path.join(B, "results_disk.json")) else None
json.dump({"A": sa, "B": sb, "C": sc, "D": sd, "texto": texto, "disco_sin_cache": disk},
          open(os.path.join(B, "results_summary.json"), "w", encoding="utf-8"), indent=1)

with open(os.path.join(B, "results_all.csv"), "w", newline="", encoding="utf-8") as f:
    w = csv.writer(f)
    w.writerow(["parte", "celda", "n", "metrica", "mediana", "min", "max"])
    for part, rows in (("A", sa), ("B", sb), ("C", sc), ("D", sd)):
        for o in rows:
            for k, d in o.items():
                if isinstance(d, dict):
                    w.writerow([part, o["celda"], o["n"], k, d["med"], d["min"], d["max"]])
print("\nresumen -> results_summary.json, results_all.csv")

if "--cleanup" in sys.argv:
    for name in ("clip.wav", "full_left.wav", "enc_out.npz"):
        p = os.path.join(B, name)
        if os.path.exists(p):
            os.remove(p)
            print("borrado", name)
    print("restantes:", sorted(n for n in os.listdir(B) if n != "venv"))
