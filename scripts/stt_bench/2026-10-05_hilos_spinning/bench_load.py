"""D. Carga y memoria. Un proceso = una medicion.
Uso: python bench_load.py <actual|hotfix> <etiqueta> [chunks_inferencia=6]
"""
import gc
import json
import os
import sys
import time

import pk
from pk import MB

CONFIGS = {
    "actual": {"encoder": 4, "decoder": 4, "nemo": 4, "spin": True},
    "hotfix": {"encoder": 2, "decoder": 1, "nemo": 1, "spin": False},
}


def main():
    cfg_name = sys.argv[1]
    label = sys.argv[2]
    n_inf = int(sys.argv[3]) if len(sys.argv) > 3 else 6
    cfg = CONFIGS[cfg_name]
    sampler = pk.RssSampler(0.05).start()
    chunks, _ = pk.load_chunks()
    vocab, blank = pk.load_vocab()
    gc.collect()
    time.sleep(0.3)
    res = {"config": cfg_name, "etiqueta": label, "ort": pk.ort.__version__,
           "ts": time.strftime("%Y-%m-%d %H:%M:%S")}
    r0, p0 = pk.mem_now()
    res["rss_antes_mb"] = round(r0 / MB, 1)
    res["priv_antes_mb"] = round(p0 / MB, 1)

    t_load0 = sampler.now()
    sess = {}
    c0 = pk.proc_cpu()
    for which in ("encoder", "decoder", "nemo"):  # mismo orden que ParakeetModel::new
        a = time.perf_counter()
        sess[which] = pk.make_session(which, cfg[which], cfg["spin"])
        res[f"carga_{which}_s"] = round(time.perf_counter() - a, 3)
        r, p = pk.mem_now()
        res[f"rss_tras_{which}_mb"] = round(r / MB, 1)
    res["carga_total_s"] = round(sum(res[f"carga_{w}_s"] for w in sess), 3)
    res["carga_cpu_s"] = round(pk.proc_cpu() - c0, 3)
    t_load1 = sampler.now()
    mi = pk.PROC.memory_info()
    res["peak_wset_os_tras_carga_mb"] = round(getattr(mi, "peak_wset", 0) / MB, 1)
    res["peak_pagefile_os_tras_carga_mb"] = round(getattr(mi, "peak_pagefile", 0) / MB, 1)
    time.sleep(0.15)
    pr, pp = sampler.peak(t_load0, sampler.now())
    res["rss_pico_carga_mb"] = round(pr / MB, 1)
    res["priv_pico_carga_mb"] = round(pp / MB, 1)

    time.sleep(2.0)
    r, p = pk.mem_now()
    res["rss_estable_cargado_mb"] = round(r / MB, 1)
    res["priv_estable_cargado_mb"] = round(p / MB, 1)

    # inferencia: pipeline completo con decode actual
    dec = pk.Decoder(sess["decoder"], blank, len(vocab))
    t_inf0 = sampler.now()
    with pk.Meter() as m:
        for c in chunks[:n_inf]:
            f, fl = pk.preprocess(sess["nemo"], c)
            e, el = pk.encode(sess["encoder"], f, fl)
            dec.decode(e[0], int(el[0]), "actual")
            del f, e
    time.sleep(0.1)
    pr, pp = sampler.peak(t_inf0, sampler.now())
    res["inferencia_chunks"] = n_inf
    res["inferencia_pared_s"] = round(m.wall, 3)
    res["inferencia_cpu_s"] = round(m.cpu, 3)
    res["rss_pico_inferencia_mb"] = round(pr / MB, 1)
    res["priv_pico_inferencia_mb"] = round(pp / MB, 1)
    r, p = pk.mem_now()
    res["rss_tras_inferencia_mb"] = round(r / MB, 1)
    res["priv_tras_inferencia_mb"] = round(p / MB, 1)

    del dec
    sess.clear()
    del sess
    gc.collect()
    r, p = pk.mem_now()
    res["rss_tras_destruir_0s_mb"] = round(r / MB, 1)
    res["priv_tras_destruir_0s_mb"] = round(p / MB, 1)
    time.sleep(0.5 if (len(sys.argv) > 4 and sys.argv[4] == "nowait") else 30.0)
    gc.collect()
    r, p = pk.mem_now()
    res["rss_tras_destruir_30s_mb"] = round(r / MB, 1)
    res["priv_tras_destruir_30s_mb"] = round(p / MB, 1)
    mi = pk.PROC.memory_info()
    res["peak_wset_os_mb"] = round(getattr(mi, "peak_wset", 0) / MB, 1)
    res["peak_pagefile_os_mb"] = round(getattr(mi, "peak_pagefile", 0) / MB, 1)
    sampler.stop()
    res["muestras_sampler"] = len(sampler.samples)

    out = os.path.join(pk.BENCH, "results_D.jsonl")
    with open(out, "a", encoding="utf-8") as f:
        f.write(json.dumps(res) + "\n")
    print(json.dumps(res, indent=1))


if __name__ == "__main__":
    main()
