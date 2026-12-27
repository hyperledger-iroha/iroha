"""Controls for selecting the pacemaker method and its source-level typing context."""

import importlib
import subprocess
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def adapter(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("sumeragi_pacemaker_ir")


@pytest.mark.parametrize(("old", "new"), [
    ("impl Pacemaker {", "impl Other {"),
    ("impl Pacemaker {", "#[cfg(test)]\nimpl Pacemaker {"),
    ("    pub fn level(&self, view:", "    #[cfg(test)]\n    pub fn level(&self, view:"),
    ("    start_level: u32,", "    #[cfg(test)]\n    start_level: u32,"),
    ("    level_cap: u32,", "    level_cap: u64,"),
    ("impl Pacemaker {", "use crate::other::*;\nimpl Pacemaker {"),
    ("impl Pacemaker {", "type u32 = u64;\nimpl Pacemaker {"),
    ("self.start_level).saturating_add(view)", "std::mem::size_of::<Self>() as u32).saturating_add(view)"),
    ('sumeragi_mutation = "ML1"', 'feature = "different"'),
])
def test_source_projection_rejects_context_drift(adapter, tmp_path, monkeypatch, old, new):
    (tmp_path / "lib.rs").write_text((adapter._SRC / "lib.rs").read_text())
    source = (adapter._SRC / "pacemaker.rs").read_text()
    assert old in source
    (tmp_path / "pacemaker.rs").write_text(source.replace(old, new, 1))
    monkeypatch.setattr(adapter, "_SRC", tmp_path)
    with pytest.raises(ValueError):
        adapter.rust_source()


def test_redirected_crate_module_is_rejected(adapter, tmp_path, monkeypatch):
    crate = (adapter._SRC / "lib.rs").read_text()
    (tmp_path / "lib.rs").write_text(crate.replace("pub mod pacemaker;", '#[path="alternate.rs"]\npub mod pacemaker;'))
    monkeypatch.setattr(adapter, "_SRC", tmp_path)
    with pytest.raises(ValueError, match="pacemaker module"):
        adapter.rust_source()


def test_production_and_ml1_are_distinguished_by_the_adapter(adapter, tmp_path):
    # Compile the extracted method with the existing specification mutant.
    # Capturing a reimplementation instead would let this control pass both times.
    path = tmp_path / "probe.rs"
    path.write_text(adapter.rust_source() + """
fn main() {
    assert_eq!(pm_level(0, 3, 2), 2);
    assert_eq!(pm_level(u32::MAX, 17, u64::MAX), 17);
}
""")
    for name, flags in [("baseline", []), ("ml1", ["--cfg", 'sumeragi_mutation="ML1"'])]:
        probe = tmp_path / name
        subprocess.run(["rustc", "--edition=2024", *flags, str(path), "-o", str(probe)],
                       cwd=ROOT, check=True, capture_output=True)
        result = subprocess.run([str(probe)], capture_output=True)
        assert (result.returncode == 0) == (name == "baseline")
