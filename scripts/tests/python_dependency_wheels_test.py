"""Require the two local dependencies of installed SDK tests to be authenticated wheels."""

import importlib.util
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
VERIFIER = ROOT / "ci/verify_privacy_python_wheel.py"


@pytest.fixture
def verifier(monkeypatch):
    spec = importlib.util.spec_from_file_location("wheel_verifier", VERIFIER)
    module = importlib.util.module_from_spec(spec)
    monkeypatch.setitem(sys.modules, spec.name, module)
    spec.loader.exec_module(module)
    return module


def test_installed_gate_uses_verified_dependencies_around_pytest():
    gate = (ROOT / "ci/check_privacy_python_sdk.sh").read_text()
    before, after = gate.split('"${VENV_DIR}/bin/python" -I -B -m pytest -q')
    assert "--install-dependencies" in before
    assert "--check-dependencies" in after
    assert "assert_expected_venv_distributions 2" in before
    assert "assert_expected_venv_distributions 2" in after
    assert "export PYTHONPATH=" not in gate


def test_norito_package_and_distribution_have_distinct_names(verifier):
    assert verifier.NORITO_OWNER.package == "norito"
    assert verifier._is_matching_distribution_entry("iroha_norito-0.1.0.dist-info", verifier.NORITO_OWNER)
    assert not verifier._is_matching_distribution_entry("iroha_norito-0.1.0.dist-info", verifier.SDK_OWNER)
    assert verifier._is_matching_distribution_entry(
        "iroha_torii_client-0.0.1.dist-info", verifier.TORII_OWNER
    )


def test_dependency_projection_binds_exact_sources_and_ignores_build_outputs(verifier, tmp_path):
    for owner in (verifier.NORITO_OWNER, verifier.TORII_OWNER):
        destination = tmp_path / owner.package
        expected = verifier.dependency_sources(ROOT, owner, destination)
        assert owner.initializer in expected
        assert all(name.startswith(owner.package + "/") and name.endswith(".py") for name in expected)
        assert not (destination / "tests").exists()
        assert (destination / "pyproject.toml").is_file()
        assert expected == verifier.dependency_sources(ROOT, owner)
        verifier.check_dependency_members(owner, tuple(expected.values()), expected)
        for changed in ((), (*expected.values(), verifier.WheelMember("extra.py", "0" * 64, 1))):
            with pytest.raises(verifier.VerificationError):
                verifier.check_dependency_members(owner, changed, expected)
        changed = dict(expected)
        changed[owner.initializer] = verifier.WheelMember(owner.initializer, "0" * 64, 1)
        with pytest.raises(verifier.VerificationError):
            verifier.check_dependency_members(owner, tuple(changed.values()), expected)


def test_dependency_sources_reject_symlinks_and_unrelated_owners(verifier, tmp_path):
    project = tmp_path / "python/iroha_torii_client"
    project.mkdir(parents=True)
    (project / "__init__.py").symlink_to(ROOT / "python/iroha_torii_client/__init__.py")
    for name in ("README.md", "pyproject.toml"):
        (project / name).write_text("test")
    with pytest.raises(verifier.VerificationError, match="symbolic"):
        verifier.dependency_sources(tmp_path, verifier.TORII_OWNER)
    with pytest.raises(verifier.VerificationError):
        verifier.dependency_sources(ROOT, verifier.SDK_OWNER)
