"""Paridad del port con la app: mismos casos que los tests Rust de chunker.rs, energy_gate.rs
y text_cleanup.rs, más el regex de espacios de model.rs. `python tests_pipeline.py` (sin pytest).
"""
import numpy as np

from pipeline import (BLOCK_SAMPLES, SAMPLE_RATE, VoicedRegion, chunk_region, clean_transcription,
                      energy_gate, join_tokens)


def voice(blocks):
    i = np.arange(blocks * BLOCK_SAMPLES, dtype=np.float32)
    return (0.1 * np.sin(2 * np.pi * 440.0 * i / SAMPLE_RATE)).astype(np.float32)


def silence(blocks):
    return np.zeros(blocks * BLOCK_SAMPLES, dtype=np.float32)


def region(blocks, dips=()):
    rms = [0.08] * blocks
    for d in dips:
        rms[d] = 0.001
    return VoicedRegion(5 * BLOCK_SAMPLES, np.full(blocks * BLOCK_SAMPLES, 0.1, np.float32), rms)


def test_chunker():
    c = chunk_region(region(250))
    assert len(c) == 1 and c[0].start_sample_abs == 5 * BLOCK_SAMPLES and c[0].samples.size == 250 * BLOCK_SAMPLES
    c = chunk_region(region(650, [150, 210]))
    assert [x.samples.size // BLOCK_SAMPLES for x in c][:2] == [210, 200] and len(c) == 3
    assert sum(x.samples.size for x in c) == 650 * BLOCK_SAMPLES
    exp = 5 * BLOCK_SAMPLES
    for x in c:
        assert x.start_sample_abs == exp
        exp += x.samples.size
    c = chunk_region(region(450))
    assert [x.samples.size // BLOCK_SAMPLES for x in c] == [200, 250]
    c = chunk_region(region(1000))
    assert all(x.duration_secs <= 30.0 for x in c) and sum(x.samples.size for x in c) == 1000 * BLOCK_SAMPLES


def test_gate():
    assert energy_gate(silence(100)) == []
    r = energy_gate(np.concatenate([silence(10), voice(20), silence(20)]))
    assert len(r) == 1 and r[0].start_sample_abs == 8 * BLOCK_SAMPLES and len(r[0].block_rms) == 27
    assert r[0].samples.size == 27 * BLOCK_SAMPLES
    assert len(energy_gate(np.concatenate([voice(15), silence(6), voice(15), silence(20)]))) == 1
    r = energy_gate(np.concatenate([voice(15), silence(15), voice(15), silence(20)]))
    assert len(r) == 2 and len(r[0].block_rms) == 20 and r[1].start_sample_abs == 28 * BLOCK_SAMPLES
    assert energy_gate(np.concatenate([silence(10), voice(1), silence(20)])) == []
    r = energy_gate(voice(10))
    assert len(r) == 1 and sum(x.samples.size for x in r) / SAMPLE_RATE > 0.9


def test_cleanup():
    assert clean_transcription("the the the the world") == "the the world"
    assert clean_transcription("muy muy bueno") == "muy muy bueno"
    assert clean_transcription("The the THE the hello") == "The the hello"
    assert clean_transcription("thank you thank you thank you thank you") == "thank you"
    assert clean_transcription("hola como estas hoy") == "hola como estas hoy"
    assert clean_transcription("[blank][blank]<unk>") == ""
    assert clean_transcription("   ") == ""
    assert clean_transcription("holá cómo estás") == "holá cómo estás"
    assert clean_transcription("[BLANK]hola") == "hola"


def test_join_tokens():
    # vocab con "▁" ya reemplazado por espacio, como en load_vocab
    assert join_tokens([" Hola", ",", " qué", " tal", "?"]) == "Hola, qué tal?"
    assert join_tokens([" est", "á", " bien", "."]) == "está bien."


if __name__ == "__main__":
    for name, fn in list(globals().items()):
        if name.startswith("test_"):
            fn()
            print("ok", name)
