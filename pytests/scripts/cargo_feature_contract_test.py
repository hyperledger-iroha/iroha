"""Check Cargo feature selection used by the all-features CI jobs."""

from pathlib import Path
import tomllib

import pytest


CRATES = Path(__file__).resolve().parents[2] / "crates"


@pytest.mark.parametrize("name", ["ivm", "ivm_abi"])
def test_ivm_derives_accept_cfg_without_enabling_structural_schema(name):
    manifest = tomllib.loads((CRATES / name / "Cargo.toml").read_text())
    assert "schema-structural" not in manifest["features"]
    checks = manifest["lints"]["rust"]["unexpected_cfgs"]["check-cfg"]
    assert 'cfg(feature, values("schema-structural"))' in checks


def test_gadget_and_axiom_backends_share_the_multicore_iterator_mode():
    core = tomllib.loads((CRATES / "iroha_core" / "Cargo.toml").read_text())
    features = core["features"]["zk-halo2-ipa-poseidon"]
    assert "dep:halo2_gadgets" in features
    assert "dep:halo2_gadget_proofs" in features
    proofs = core["dependencies"]["halo2_gadget_proofs"]
    assert proofs["package"] == "halo2_proofs"
    assert proofs["optional"] and not proofs["default-features"]
    assert "multicore" in proofs["features"]
    assert "multicore" in core["dependencies"]["halo2_proofs"]["features"]
