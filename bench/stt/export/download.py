"""Baja los checkpoints HF (formato transformers) y registra el commit exacto usado.

Uso: python export/download.py  → models/hf/<nombre>/ + models/hf/revisions.json
"""
import json
from pathlib import Path

from huggingface_hub import HfApi, snapshot_download

REPOS = {
    "v3": "nvidia/parakeet-tdt-0.6b-v3",
    "ultra": "moondream/parakeet-ultra",
    "redux": "moondream/parakeet-redux",
}
# Solo lo necesario para transformers: el .nemo y el gguf de v3 no se bajan.
PATTERNS = ["config.json", "model.safetensors", "tokenizer.json", "ternary.json", "*.md",
            "generation_config.json", "processor_config.json", "tokenizer_config.json"]

root = Path(__file__).resolve().parent.parent / "models" / "hf"
root.mkdir(parents=True, exist_ok=True)
api = HfApi()
revisions = {}
for name, repo in REPOS.items():
    sha = api.model_info(repo).sha
    path = snapshot_download(repo, revision=sha, allow_patterns=PATTERNS, local_dir=root / name)
    revisions[name] = {"repo": repo, "revision": sha}
    print(name, sha, path, flush=True)
(root / "revisions.json").write_text(json.dumps(revisions, indent=2))
