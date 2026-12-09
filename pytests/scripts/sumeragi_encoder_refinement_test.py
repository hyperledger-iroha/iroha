"""Native producer, parity, terminal geometry and Lean padding regression checks."""

import importlib
from pathlib import Path
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def encoder(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_encoder_refinement")


def changed(encoder, file, old, new):
    sources = encoder.load_sources()
    path = getattr(encoder, file)
    assert old in sources[path]
    sources[path] = sources[path].replace(old, new, 1)
    return encoder.generate(sources)


@pytest.mark.parametrize(("old", "new", "expected"), [
    ("offset = stripe * self.k", "offset = stripe + self.k", "stripe + k * maximumRow"),
    ("split_at_mut(self.k * row_bytes)", "split_at_mut(self.k + row_bytes)", "Nat := k + rowBytes"),
    ("min(self.k * row_bytes)", "min(self.k + row_bytes)", "min (payload - offset) (k + rowBytes)"),
    ("data[remaining..].fill(0)", "data[remaining..].fill(1)", "replicate (capacity - remaining) 1"),
])
def test_native_byte_arithmetic_and_padding_reach_lean(encoder, old, new, expected):
    rules = changed(encoder, "COMPACT", old, new)
    assert expected in rules and rules != encoder.OUTPUT.read_text()


@pytest.mark.parametrize(("file", "old", "new"), [
    ("FUNDED", "buffers(shape, false, budget)?", "buffers(shape, true, budget)?"),
    ("FUNDED", ".encode_into(payload, codeword", ".encode_into(&payload[1..], codeword"),
    ("FUNDED", "self.codeword.as_slice()", "&self.codeword.as_slice()[1..]"),
    ("FUNDED", "self.codeword.belongs_to(budget)", "true"),
    ("COMPACT", 'path = "compact/funded.rs"', 'path = "wrong/funded.rs"'),
    ("RS16", 'path = "rs16/kernel.rs"', 'path = "wrong/kernel.rs"'),
    ("COMPACT", "pub fn encode_into(", "#[cfg(test)] pub fn encode_into("),
    ("COMPACT", "workspace, choose_backend())", "workspace, Backend::Scalar)"),
    ("COMPACT", "payload.div_ceil(capacity)", "payload / capacity"),
    ("COMPACT", "remaining.div_ceil(2 * k)", "remaining.div_ceil(k)"),
    ("COMPACT", "stripe + 1 == self.stripes", "stripe == self.stripes"),
    ("COMPACT", "(index % n) * row_bytes", "(index / n) * row_bytes"),
    ("COMPACT", "start..start + n * self.row_bytes(stripe)", "start..start + n * self.maximum_row"),
    ("COMPACT", "workspace.len() < self.workspace", "workspace.len() > self.workspace"),
    ("COMPACT", "for stripe in 0..self.stripes", "for stripe in 1..self.stripes"),
    ("COMPACT", "&payload[offset..offset + remaining]", "&payload[..remaining]"),
    ("COMPACT", "data[remaining..].fill(0)", "data[..remaining].fill(0)"),
    ("COMPACT", "work.parity, data, parity, backend", "work.weights, data, parity, backend"),
    ("COMPACT", "zip(coefficients.chunks_exact(k))", "zip(coefficients.chunks_exact(k).rev())"),
    ("COMPACT", ".zip(data.chunks_exact(row_bytes)),\n            output,",
     ".zip(data.chunks_exact(2)),\n            output,"),
])
def test_changed_funding_shape_copy_or_parity_wiring_is_refused(encoder, file, old, new):
    with pytest.raises(ValueError):
        changed(encoder, file, old, new)


def test_kernel_rejects_nonzero_terminal_padding(encoder, tmp_path):
    rules = encoder.generate(encoder.load_sources())
    assert rules == encoder.OUTPUT.read_text()
    nonzero = changed(encoder, "COMPACT", "data[remaining..].fill(0)", "data[remaining..].fill(1)")
    proof = (encoder.OUTPUT.parent / "AvailabilityEncoder.lean").read_text()
    marker = "import Sumeragi.AvailabilityEncoderRules\n"
    assert proof.count(marker) == 1
    imports, proofs = proof.replace(marker, "").split("\n\n", 1)
    source = tmp_path / "Encoder.lean"
    for definitions, succeeds in ((rules, True), (nonzero, False)):
        source.write_text(f"{imports}\n\n{definitions}\n\n{proofs}")
        result = subprocess.run(["lake", "env", "lean", str(source)], cwd=ROOT / "formal/lean",
                                capture_output=True, text=True, timeout=180)
        assert (result.returncode == 0) == succeeds, result.stdout + result.stderr
        if not succeeds:
            assert "error:" in result.stdout + result.stderr
