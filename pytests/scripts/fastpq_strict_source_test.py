"""Validate and stress the Rust source linkage of FastpqStrictSource."""

from pathlib import Path
import importlib
import re
import sys

import pytest


@pytest.fixture
def strict(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    return importlib.import_module("fastpq_strict_source")


def test_exact_rust_bodies_and_literals(strict):
    point = strict.POINT.read_text()
    field = strict.FIELD.read_text()
    lean = strict.TARGET.read_text()
    assert strict.generate(lean, point, field) == lean
    for name, sig in strict.FUNCTIONS.items():
        text = strict.normalize(field if name == "pow_p58" else point.split("#[cfg(test)]")[0])
        _, fragment = strict.body(text, name)
        assert fragment.replace(" .", ".") in text
        assert lean.count(f"def {name} {sig} := keyBody!{{\n{fragment}\n}}") == 1
    for name in strict.CONSTANTS:
        original = field if name == "ONE" else point
        encoded = re.search(rf'const {name}: [^;]*?"([a-f0-9]{{64}})"', original)
        literal = lean.split(f"def {name} : Fp := FiatPoint.read")[1].split("] rfl")[0]
        assert bytes(int(x, 16) for x in re.findall(r"0x[0-9a-f]+", literal)) == bytes.fromhex(encoded[1])


def test_unknown_grammar_and_unbalanced_items(strict):
    for fragment in ("fn f() {\nrun!(@)\n}", "fn f() {\nif x {\n}", "fn f() {\n}\nfn f() {\n}"):
        with pytest.raises(ValueError):
            strict.body(fragment, "f")
    with pytest.raises(ValueError):
        strict.constants("const ONE: Fp = from_hex!(\"ff\");", ("ONE",))
    with pytest.raises(ValueError):
        strict.normalize("/* unsupported */ fn f() {}")
    with pytest.raises(ValueError):
        strict.sections("mod tests {}", strict.FIELD.read_text())


@pytest.mark.parametrize("part,old,new", [
    ("field", "curve25519_64 as fiat", "other_backend as fiat"),
    ("field", "bytes[31] &= 0x7f", "bytes[31] &= 127"),
    ("field", "self.square_n(1)", "self.square_n(0x01)"),
    ("point", "bytes[0] = 0xec", "bytes[0] = 236"),
    ("point", "fn sqrt(z: Fp)", "fn sqrt(z: Other)"),
])
def test_reject_unreviewed_bindings(strict, part, old, new):
    sources = {"point": strict.POINT.read_text(), "field": strict.FIELD.read_text()}
    assert old in sources[part]
    sources[part] = sources[part].replace(old, new, 1)
    with pytest.raises(ValueError, match="surrounding source changed"):
        strict.sections(**sources)


def test_reject_missing_or_duplicate_sections(strict):
    current = strict.TARGET.read_text()
    point, field = strict.POINT.read_text(), strict.FIELD.read_text()
    mark = "-- BEGIN strict-source exponent\n"
    for broken in (current + mark, current.replace(mark, "")):
        with pytest.raises(ValueError, match="missing or duplicate"):
            strict.generate(broken, point, field)


def test_cli_refresh_only_copied_sections(strict, tmp_path, monkeypatch):
    current = strict.TARGET.read_text()
    copied = tmp_path / strict.TARGET.name
    copied.write_text(current.replace("let sign =", "let stale ="))
    monkeypatch.setattr(strict, "TARGET", copied)
    monkeypatch.setattr(sys, "argv", ["strict-source", "--check"])
    with pytest.raises(SystemExit) as error:
        strict.main()
    assert error.value.code == 2
    monkeypatch.setattr(sys, "argv", ["strict-source", "--write"])
    strict.main()
    assert copied.read_text() == current
    monkeypatch.setattr(sys, "argv", ["strict-source", "--check"])
    strict.main()
