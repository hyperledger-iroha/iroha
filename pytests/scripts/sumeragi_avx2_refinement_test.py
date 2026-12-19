"""Check AVX2 instruction bindings and show that a changed table base breaks the lane proof."""

import importlib
from pathlib import Path
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def adapter():
    sys.path.insert(0, str(ROOT / "scripts/formal"))
    try:
        yield importlib.import_module("sumeragi_avx2_refinement")
    finally:
        sys.path.pop(0)


def mutate(adapter, old, new):
    source = adapter.scalar.load_sources()
    text = source[adapter.KERNEL]
    start = text.index("mod avx2 {")
    assert old in text[start:]
    source[adapter.KERNEL] = text[:start] + text[start:].replace(old, new, 1)
    return source


@pytest.mark.parametrize(("old", "new"), [
    ("_mm256_unpackhi_epi8(product_low, product_high)", "_mm256_unpacklo_epi8(product_low, product_high)"),
    ("input.add(32).cast()", "input.add(16).cast()"),
    ("split(first, _mm256_setzero_si256(), low_bytes)", "split(_mm256_setzero_si256(), first, low_bytes)"),
    ("_mm256_shuffle_epi8(broadcast(&tables.0[position]), nibbles)", "_mm256_shuffle_epi8(nibbles, broadcast(&tables.0[position]))"),
    ("_mm256_srli_epi16::<4>(high)", "_mm256_srli_epi16::<3>(high)"),
    ('#[target_feature(enable = "avx2")]', '#[target_feature(enable = "sse2")]'),
    ("tail(tables, sources, destination, offset, accumulate)", "tail(tables, sources, destination, 0, accumulate)"),
])
def test_changed_lane_instructions_rejected(adapter, old, new):
    with pytest.raises(ValueError):
        adapter.generate(mutate(adapter, old, new))


def test_original_avx2_module_matches(adapter):
    assert adapter.generate(adapter.scalar.load_sources()) == adapter.OUTPUT.read_text()


def test_wrong_product_table_half_breaks_word_theorem(adapter, tmp_path):
    source = mutate(adapter, "tables.0[4 + position]", "tables.0[3 + position]")
    rules = adapter.generate(source)
    assert "highBase : Nat := 3" in rules
    lean = ROOT / "formal/lean"
    original = (adapter.OUTPUT.parent / "AvailabilityAvx2.lean").read_text()
    theorem = original.split("private theorem high_table_base", 1)[1].split("\n\n", 1)[0]
    mutant = tmp_path / "ChangedAvx2.lean"
    mutant.write_text(rules + "\nnamespace Sumeragi.Availability.Avx2\n"
                      + "private theorem high_table_base" + theorem + "\nend Sumeragi.Availability.Avx2\n")
    result = subprocess.run(["lake", "env", "lean", str(mutant)], cwd=lean, capture_output=True,
                            text=True, timeout=120)
    output = result.stdout + result.stderr
    assert result.returncode and "is false" in output and "Avx2Rules.highBase" in output, output
