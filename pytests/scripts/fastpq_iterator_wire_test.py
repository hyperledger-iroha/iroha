"""Check the production declarations and reproducible compiled wire fixtures."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def wire():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_iterator_wire")


@pytest.mark.parametrize("name", ["AxtBundleWire", "EffectBundleWire"])
def test_wire(wire, name):
    text = wire.source()
    assert "crate::backend" not in text
    part = wire.declaration(text, name)
    assert part.index("version: u16") < part.index("intermediate_roots: Vec<[u8; 32]>")
    assert part.index("intermediate_roots:") < part.index("segments: Vec<Vec<u8>>")
    for bad in (text + text, text.replace(name, ""), text.replace("NoritoSerialize", "")):
        with pytest.raises(ValueError):
            wire.declaration(bad, name)


def test_compiled_frames(wire, tmp_path):
    lib = os.getenv("FASTPQ_ITERATOR_NORITO")
    if not lib:
        pytest.skip("set FASTPQ_ITERATOR_NORITO")
    wire.oracle(tmp_path, Path(lib))
    assert len(list(tmp_path.glob("*.bin"))) == 8
    for n, size in [(1, 71), (2, 265), (5, 33364), (128, 17735)]:
        left, right = [(tmp_path / f"{name}-{n}.bin").read_bytes() for name in ("axt", "effect")]
        assert len(left) == len(right) == size
        assert left[:40] != right[:40]
        assert left[40:] == right[40:]
        assert int.from_bytes(left[23:31], "little") == size - 40
