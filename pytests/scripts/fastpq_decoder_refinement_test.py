"""Functional source correspondence for the q77 challenge tape decoder."""

import importlib
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def decoder(monkeypatch):
    """Use the repository's Rust token checker and the checked-in Lean model."""
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_decoder_refinement")


def test_checked_in_rules(decoder, monkeypatch, capsys):
    """Check actual translation and both public command modes."""
    monkeypatch.setattr(sys, "argv", ["fastpq_decoder_refinement.py", "--check"])
    decoder.main()
    assert "Matched q77" in capsys.readouterr().out
    monkeypatch.setattr(sys, "argv", ["fastpq_decoder_refinement.py", "--print"])
    decoder.main()
    source = decoder.LEAN.read_text(encoding="utf-8")
    assert capsys.readouterr().out == source.split(decoder.BEGIN)[1].split(decoder.END)[0]


@pytest.mark.parametrize(("name", "before", "after", "translation"), [
    ("compact_challenge.rs", "usize = 77;", "usize = 76;", "next.length = 76"),
    ("compact_challenge.rs", "usize = 87;", "usize = 86;", "pull 86 stream"),
    ("compact_challenge.rs", "CONSTRAINTS * 4 + 6", "CONSTRAINTS * 4 + 8", "923 * 4 + 8"),
    ("compact_challenge.rs", "word < FIELD_MODULUS", "word <= FIELD_MODULUS", "· ≤ 18446"),
    ("compact_challenge.rs", "candidate >= limit", "candidate > limit", "if c > 18446"),
    ("compact_challenge.rs", "word == 0", "word != 0", "tail.all (· != 0)"),
    ("poseidon.rs", "0xffff_ffff_0000_0001", "0xffff_ffff_0000_0002", "18446744069414584322"),
])
def test_translation_changes_with_source(decoder, name, before, after, translation):
    """Numerical and guard changes alter Lean and fail the source comparison."""
    source = decoder.sources()
    assert before in source[name]
    source[name] = source[name].replace(before, after)
    assert translation in decoder.translate(source)
    with pytest.raises(ValueError, match="translation differs"):
        decoder.check(source, decoder.LEAN.read_text(encoding="utf-8"))


@pytest.mark.parametrize(("before", "after"), [
    ("from_le_bytes", "from_be_bytes"),
    ("fields[0][1..]", "fields[0][2..]"),
    ("queries.insert(at, position)", "queries.push(position)"),
    ("raw.len() !=", "raw.len() <"),
    ("pub fn decode(", "#[cfg(test)] pub fn decode("),
    ("pub fn decode(", "pub fn decode(&self) {} pub fn decode("),
    ("pub fn decode(", "pub fn decode(" + "/* ignored */" + "x: u8, "),
    ("xof.update(body);", "xof.update(body); xof.update(body);"),
])
def test_reject_untranslated_change(decoder, before, after):
    """Do not accept changed control flow or decoy declarations."""
    files = decoder.sources()
    assert before in files[decoder.CHALLENGE]
    files[decoder.CHALLENGE] = files[decoder.CHALLENGE].replace(before, after)
    with pytest.raises(ValueError):
        decoder.translate(files)


def test_reject_changed_generated_rules(decoder):
    """A mismatch on the Lean side also fails the check."""
    lean = decoder.LEAN.read_text(encoding="utf-8")
    with pytest.raises(ValueError, match="translation differs"):
        decoder.check(decoder.sources(), lean.replace("pull 87 stream", "pull 77 stream"))
    with pytest.raises(ValueError, match="duplicated"):
        decoder.check(decoder.sources(), lean + decoder.BEGIN)
