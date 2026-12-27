"""Source routing of the Parliament and governed upgrade proof inputs."""

import importlib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.mark.parametrize(("path", "edge", "prefix"), [
    ("crates/iroha_core/src/governance/mod.rs", "pub mod parliament_anonymous;", "#[cfg(test)]"),
    ("crates/iroha_core/src/governance/parliament_anonymous.rs", "mod restore;", '#[path = "other.rs"]'),
    ("crates/iroha_core/src/runtime.rs", "pub(crate) mod change_set;", '#[path = "other.rs"]'),
    ("crates/iroha_core/src/runtime.rs", "pub mod attestation;", '#[path = "other.rs"]'),
    ("crates/iroha_core/src/sumeragi/mod.rs", "pub mod schedule;", "#[cfg(test)]"),
    ("crates/iroha_data_model/src/sumeragi_finality.rs", "mod epoch_graph;", '#[path = "other.rs"]'),
    ("crates/iroha_data_model/src/runtime/lifecycle.rs", "mod checked;", '#[path = "other.rs"]'),
    ("crates/iroha_data_model/src/lib.rs", "pub mod parameter;", "#[cfg(test)]"),
    ("crates/iroha_data_model/src/governance/anonymous_ballot.rs", "mod purpose;", "#[cfg(test)]"),
])
def test_proved_module_must_own_the_production_source(monkeypatch, tmp_path, path, edge, prefix):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    gate = importlib.import_module("parliament_rust_refinement")
    for name in gate.MODULES:
        target = tmp_path / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text((ROOT / name).read_text())
    gate.check_modules(tmp_path)
    source = tmp_path / path
    assert source.read_text().count(edge) == 1
    source.write_text(source.read_text().replace(edge, prefix + "\n" + edge))
    with pytest.raises(ValueError):
        gate.check_modules(tmp_path)
