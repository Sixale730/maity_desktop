"""Herramienta local para corregir el set de ORO. Solo localhost: el audio de llamadas reales
nunca sale de la máquina (por eso no es un artifact publicado).

  python label_server.py --draft v3-int8     → http://127.0.0.1:8765

- Borrador = hipótesis de `--draft` (out/<sistema>/hyps.jsonl). Usar v3-int8 sesga la referencia
  A FAVOR del incumbente: Ultra y Redux tienen que ganarle igual → el sesgo es conservador.
  Por eso es el default; NO usar como borrador a un candidato (Ultra/Redux).
- Guarda en data/refs/gold.jsonl en cada "Guardar" (reescritura atómica).

Reglas de transcripción (también en pantalla):
  * Canal L (micrófono): SOLO lo que dice el usuario. Si se oye al interlocutor por las bocinas,
    NO se transcribe — eso es justo la fuga que mide el Experimento 2.
  * Canal R (sistema): todo lo que se oye.
  * Literal: muletillas incluidas ("este", "o sea"), números como se dicen, sin corregir gramática.
  * Palabra ininteligible: [?]. Chunk inservible o que NO es llamada (video, podcast, música,
    audio roto): bucket "unusable" → queda fuera del scoring.
"""
from __future__ import annotations

import argparse
import json
import os
import tempfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import unquote

HERE = Path(__file__).resolve().parent
DATA = HERE / "data"
GOLD = DATA / "refs" / "gold.jsonl"

PAGE = r"""<!doctype html><html lang="es"><head><meta charset="utf-8"><title>Oro STT</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
:root{--bg:#fafaf9;--fg:#1c1917;--mut:#78716c;--card:#fff;--line:#e7e5e4;--acc:#0f766e;--warn:#b45309}
@media (prefers-color-scheme:dark){:root{--bg:#1c1917;--fg:#f5f5f4;--mut:#a8a29e;--card:#292524;--line:#44403c;--acc:#2dd4bf;--warn:#fbbf24}}
body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.5 system-ui,sans-serif}
main{max-width:860px;margin:0 auto;padding:16px}
.card{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:16px;margin:12px 0}
.meta{color:var(--mut);font-size:13px;display:flex;gap:14px;flex-wrap:wrap}
.chan{font-weight:600;color:var(--acc)} .chan.L{color:var(--warn)}
textarea{width:100%;box-sizing:border-box;min-height:120px;font:16px/1.5 system-ui;padding:10px;border:1px solid var(--line);border-radius:8px;background:var(--bg);color:var(--fg)}
audio{width:100%;margin:8px 0}
button,select{font:inherit;padding:6px 12px;border-radius:8px;border:1px solid var(--line);background:var(--card);color:var(--fg);cursor:pointer}
button.pri{background:var(--acc);color:#fff;border-color:var(--acc)}
.bar{display:flex;gap:8px;align-items:center;flex-wrap:wrap}
.rules{font-size:13px;color:var(--mut)} progress{width:100%}
</style></head><body><main>
<h1 style="font-size:20px;margin:4px 0">Referencia de oro</h1>
<progress id="prog" value="0" max="1"></progress>
<div class="meta" id="stats"></div>
<div class="card" id="c"></div>
<details class="rules"><summary>Reglas</summary><ul>
<li><b>Canal L (micrófono):</b> solo lo que dice el usuario. La voz del interlocutor que se cuela por las bocinas NO se escribe.</li>
<li><b>Canal R (sistema):</b> todo lo que se oye.</li>
<li>Literal: muletillas incluidas, números como se dicen, sin corregir gramática. Ininteligible: <code>[?]</code>.</li>
<li>Atajos: <kbd>Ctrl+Enter</kbd> guardar y siguiente · <kbd>Ctrl+Espacio</kbd> play/pausa · <kbd>Ctrl+←</kbd> atrás 3 s · <kbd>Ctrl+↓</kbd> velocidad.</li>
</ul></details>
</main><script>
let items=[],i=0;const $=s=>document.querySelector(s);
async function load(){items=await (await fetch('/api/items')).json();i=Math.max(0,items.findIndex(x=>!x.done));if(i<0)i=0;render()}
function render(){const it=items[i];if(!it){$('#c').textContent='Sin chunks.';return}
const done=items.filter(x=>x.done).length;$('#prog').max=items.length;$('#prog').value=done;
const mins=items.filter(x=>x.done).reduce((a,x)=>a+x.dur,0)/60;
$('#stats').innerHTML=`<span>${done}/${items.length} chunks</span><span>${mins.toFixed(1)} min corregidos</span>`;
$('#c').innerHTML=`<div class="meta"><span class="chan ${it.channel}">Canal ${it.channel} · ${it.channel=='L'?'micrófono — solo el usuario':'sistema — interlocutor'}</span>
<span>${it.id}</span><span>${it.dur.toFixed(1)} s</span><span>SNR ${it.snr_db} dB · xtalk ${it.xtalk_corr} · overlap ${it.overlap}</span><span>auto: ${it.auto_bucket}</span></div>
<audio id="a" controls src="/audio/${encodeURI(it.path)}"></audio>
<textarea id="t"></textarea>
<div class="bar"><label>Bucket <select id="b"><option value="">auto (${it.auto_bucket})</option><option>clean</option><option>noisy</option><option value="unusable">inservible / no es llamada</option></select></label>
<span style="flex:1"></span><button id="prev">← Anterior</button><button class="pri" id="save">Guardar y siguiente</button></div>`;
$('#t').value=it.text;$('#b').value=it.bucket||'';$('#a').play().catch(()=>{});
$('#prev').onclick=()=>{if(i>0){i--;render()}};$('#save').onclick=save;$('#t').focus()}
async function save(){const it=items[i];it.text=$('#t').value.trim();it.bucket=$('#b').value||null;it.done=true;
const r=await fetch('/api/save',{method:'POST',headers:{'content-type':'application/json'},body:JSON.stringify({id:it.id,text:it.text,bucket:it.bucket})});
if(!r.ok){alert('No se guardó');return}if(i<items.length-1)i++;render()}
document.addEventListener('keydown',e=>{const a=$('#a');if(!e.ctrlKey)return;
if(e.key==='Enter'){e.preventDefault();save()}else if(e.code==='Space'){e.preventDefault();a.paused?a.play():a.pause()}
else if(e.key==='ArrowLeft'){e.preventDefault();a.currentTime=Math.max(0,a.currentTime-3)}
else if(e.key==='ArrowDown'){e.preventDefault();a.playbackRate=a.playbackRate>=1?0.75:1}});
load();
</script></body></html>"""


def load_jsonl(path: Path) -> list[dict]:
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def build_items(draft: str) -> list[dict]:
    from score import bucket_of

    ids = (DATA / "gold_ids.txt").read_text().split()
    rows = {r["id"]: r for r in load_jsonl(DATA / "manifest.jsonl")}
    drafts = {h["id"]: h["text"] for h in load_jsonl(HERE / "out" / draft / "hyps.jsonl")}
    gold = {g["id"]: g for g in load_jsonl(GOLD)}
    items = []
    for cid in ids:
        r = rows[cid]
        g = gold.get(cid)
        items.append({**r, "auto_bucket": bucket_of(r, None), "done": g is not None,
                      "text": g["text"] if g else drafts.get(cid, ""), "bucket": g.get("bucket") if g else None})
    return items


def save(entry: dict) -> None:
    gold = {g["id"]: g for g in load_jsonl(GOLD)}
    gold[entry["id"]] = {"id": entry["id"], "text": entry["text"], "bucket": entry.get("bucket")}
    GOLD.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=GOLD.parent, suffix=".tmp")
    with os.fdopen(fd, "w", encoding="utf-8") as fh:
        for g in sorted(gold.values(), key=lambda g: g["id"]):
            fh.write(json.dumps(g, ensure_ascii=False) + "\n")
    os.replace(tmp, GOLD)


def make_handler(draft: str):
    class H(BaseHTTPRequestHandler):
        def _send(self, code, body: bytes, ctype: str):
            self.send_response(code)
            self.send_header("content-type", ctype)
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self):
            if self.path == "/":
                return self._send(200, PAGE.encode("utf-8"), "text/html; charset=utf-8")
            if self.path == "/api/items":
                return self._send(200, json.dumps(build_items(draft), ensure_ascii=False).encode("utf-8"),
                                  "application/json")
            if self.path.startswith("/audio/"):
                p = (DATA / unquote(self.path[len("/audio/"):])).resolve()
                if DATA.resolve() in p.parents and p.suffix == ".wav" and p.exists():
                    return self._send(200, p.read_bytes(), "audio/wav")
            self._send(404, b"no", "text/plain")

        def do_POST(self):
            if self.path != "/api/save":
                return self._send(404, b"no", "text/plain")
            body = json.loads(self.rfile.read(int(self.headers["content-length"])))
            save(body)
            self._send(200, b"ok", "text/plain")

        def log_message(self, *a):
            pass

    return H


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--draft", default="v3-int8")
    ap.add_argument("--port", type=int, default=8765)
    args = ap.parse_args()
    print(f"http://127.0.0.1:{args.port}  (borrador: {args.draft})")
    ThreadingHTTPServer(("127.0.0.1", args.port), make_handler(args.draft)).serve_forever()


if __name__ == "__main__":
    main()
