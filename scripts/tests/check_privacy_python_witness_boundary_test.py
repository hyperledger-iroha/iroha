from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
MODULE_PATH = REPO_ROOT / "scripts/check_privacy_python_witness_boundary.py"
SPEC = importlib.util.spec_from_file_location(
    "privacy_python_witness_boundary", MODULE_PATH
)
assert SPEC is not None and SPEC.loader is not None
checker = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = checker
SPEC.loader.exec_module(checker)


def _write_fixture(
    root: Path, *, extra_rust: str = "", registry_suffix: str = ""
) -> None:
    rust_root = root / "python/iroha_python/iroha_python_rs/src"
    python_root = root / "python/iroha_python/src/iroha_python"
    rust_root.mkdir(parents=True)
    python_root.mkdir(parents=True)
    (rust_root / "lib.rs").write_text(
        "#[pymethods]\n"
        "impl TransactionBuilder {\n"
        f"    {extra_rust}\n"
        "}\n",
        encoding="utf-8",
    )
    (rust_root / "privacy_native_actions.rs").write_text(
        "enum PrivacyNativeActionRequestV1 { Generic(GenericRequest) }\n", encoding="utf-8"
    )
    (rust_root / "privacy_wallet_worker.rs").write_text(
        """fn retained_protocol(protocol: &str) {
    let protocol_id = protocol;
    match protocol_id {
        PrivacyRuntimeProtocolIdV1::PqMaspStarkV1 => {}
        PrivacyRuntimeProtocolIdV1::IrohaZkAmsV1
        | PrivacyRuntimeProtocolIdV1::VegaExistingCredentialZkV1
        | PrivacyRuntimeProtocolIdV1::IrohaZkX509StarkP256V1 => {
            return Err(WorkerError::UnsupportedProtocol);
        }
    }
}

fn next_function() {}
""",
        encoding="utf-8",
    )
    (python_root / "tx.py").write_text(
        """class TransactionDraft:
    def add_instruction(self, instruction):
        pass
""",
        encoding="utf-8",
    )
    registry = ",\n".join(
        f"    {protocol!r}: 'schema-{index}'"
        for index, protocol in enumerate(checker.GENERIC_PROTOCOLS)
    )
    (python_root / "privacy_wallet_worker.py").write_text(
        f"""PRIVACY_GENERIC_WORKER_OPERATION_SCHEMAS_V1 = {{
{registry}{registry_suffix}
}}
PRIVACY_WORKER_OPERATION_SCHEMAS_V1 = {{
    **PRIVACY_GENERIC_WORKER_OPERATION_SCHEMAS_V1,
    "ironwood-halo2-actions-v1": "ironwood_note_action_v1",
}}

class PrivacyWalletWorkerControllerV1:
    def execute(
        self,
        handle,
        binding,
        *,
        canonical_public_intent,
        canonical_execution_plan,
    ):
        pass

__all__ = {list(checker.WORKER_TOP_LEVEL_EXPORTS)!r}
""",
        encoding="utf-8",
    )
    exports = ",\n".join(repr(name) for name in checker.WORKER_TOP_LEVEL_EXPORTS)
    imports = ",\n    ".join(checker.WORKER_TOP_LEVEL_EXPORTS)
    (python_root / "crypto.py").write_text("", encoding="utf-8")
    (python_root / "__init__.py").write_text(
        f"""from .privacy_wallet_worker import (
    {imports}
)

_BASE_EXPORTS = [
{exports}
]
_CRYPTO_EXPORTS = []
""",
        encoding="utf-8",
    )


def test_live_tree_is_release_ready() -> None:
    report = checker.inspect_repository(REPO_ROOT)
    assert report.structural_errors == ()
    assert report.raw_witness_families == ()
    assert report.release_ready


def test_fully_worker_owned_fixture_passes(tmp_path: Path) -> None:
    _write_fixture(tmp_path)
    report = checker.inspect_repository(tmp_path)
    assert report.structural_errors == ()
    assert report.raw_witness_families == ()
    assert report.release_ready


@pytest.mark.parametrize(
    ("family", "method"),
    [(family, methods[0]) for family, methods in checker.RAW_WITNESS_FAMILIES],
)
def test_each_raw_witness_family_fails_release_readiness(
    tmp_path: Path, family: str, method: str
) -> None:
    _write_fixture(tmp_path, extra_rust=f"fn {method}() {{}}")
    report = checker.inspect_repository(tmp_path)
    assert report.structural_errors == ()
    assert report.raw_witness_families == (family,)
    assert not report.release_ready


def test_direct_bundle_method_fails_closed(tmp_path: Path) -> None:
    _write_fixture(
        tmp_path,
        extra_rust="fn sign_privacy_orchard_note_action_v1(execution_bundle: Vec<u8>) {}",
    )
    report = checker.inspect_repository(tmp_path)
    assert any(
        "forbidden 'execution_bundle'" in error for error in report.structural_errors
    )
    assert any(
        "legacy direct owner-bundle" in error for error in report.structural_errors
    )
    assert not report.release_ready


@pytest.mark.parametrize(
    "label", [label for label, _, _ in checker.UNPROVABLE_PROTOCOLS]
)
def test_unprovable_protocol_in_the_worker_registry_is_rejected(
    tmp_path: Path, label: str
) -> None:
    _write_fixture(tmp_path, registry_suffix=f",\n    {label!r}: 'schema'")
    errors = checker.inspect_repository(tmp_path).structural_errors
    assert any("exact ordered generic nine" in error for error in errors)
    assert f"{label} is incorrectly routed through the generic worker" in errors


@pytest.mark.parametrize(("label", "runtime_id"), [
    (label, runtime_id) for label, runtime_id, _ in checker.UNPROVABLE_PROTOCOLS
])
def test_worker_must_reject_every_unprovable_protocol(
    tmp_path: Path, label: str, runtime_id: str
) -> None:
    _write_fixture(tmp_path)
    path = tmp_path / "python/iroha_python/iroha_python_rs/src/privacy_wallet_worker.rs"
    source = path.read_text()
    # An accepting arm must not satisfy the rejection requirement.
    path.write_text(
        source.replace(f"PrivacyRuntimeProtocolIdV1::{runtime_id}", "PrivacyRuntimeProtocolIdV1::Other")
        .replace("PqMaspStarkV1 => {}", f"PqMaspStarkV1 | PrivacyRuntimeProtocolIdV1::{runtime_id} => {{}}")
    )
    assert checker.inspect_repository(tmp_path).structural_errors == (
        f"Rust generic worker does not explicitly reject {label}",
    )


def test_renamed_raw_parameter_and_missing_top_level_export_fail_closed(
    tmp_path: Path,
) -> None:
    _write_fixture(
        tmp_path,
        extra_rust="fn renamed_constructor(blindings: Vec<Vec<u8>>) {}",
    )
    init_path = tmp_path / "python/iroha_python/src/iroha_python/__init__.py"
    init_path.write_text(
        init_path.read_text(encoding="utf-8").replace(
            "'PrivacyWalletWorkerControllerV1',\n", ""
        ),
        encoding="utf-8",
    )
    report = checker.inspect_repository(tmp_path)
    assert any(
        "raw witness parameters: blindings" in error
        for error in report.structural_errors
    )
    assert any(
        "does not export the complete worker contract" in error
        for error in report.structural_errors
    )
    assert not report.release_ready


@pytest.mark.parametrize("surface", ["lib.rs", "tx.py"])
@pytest.mark.parametrize("method", checker.RETIRED_X509_METHODS)
def test_retired_x509_producer_is_rejected(tmp_path: Path, surface: str, method: str) -> None:
    _write_fixture(tmp_path)
    if surface == "lib.rs":
        path = tmp_path / "python/iroha_python/iroha_python_rs/src/lib.rs"
        source = path.read_text().replace(
            "impl TransactionBuilder {", f"impl TransactionBuilder {{\n    fn {method}() {{}}"
        )
    else:
        path = tmp_path / "python/iroha_python/src/iroha_python/tx.py"
        source = path.read_text() + f"\n    def {method}(self): pass\n"
    path.write_text(source)
    assert checker.inspect_repository(tmp_path).structural_errors == (
        f"retired X509 producer remains public: {method}",
    )


@pytest.mark.parametrize(("label", "variant"), [
    (label, variant) for label, _, variant in checker.UNPROVABLE_PROTOCOLS
])
def test_generic_action_bypass_is_rejected(tmp_path: Path, label: str, variant: str) -> None:
    _write_fixture(tmp_path)
    path = tmp_path / "python/iroha_python/iroha_python_rs/src/privacy_native_actions.rs"
    path.write_text(f"enum PrivacyNativeActionRequestV1 {{ {variant}(OldMutableRequest) }}")
    assert checker.inspect_repository(tmp_path).structural_errors == (
        f"{label} is incorrectly routed through the generic action dispatcher",
    )


@pytest.mark.parametrize("replacement", [
    '"iroha-zk-x509-stark-p256-v1": "ironwood_note_action_v1"',
    '"ironwood-halo2-actions-v1": "orchard_note_action_v1"',
    '"ironwood-halo2-actions-v1": "ironwood_note_action_v1", "unknown-v1": "unknown"',
])
def test_additive_worker_registry_cannot_widen_or_reinterpret_originals(tmp_path: Path, replacement: str) -> None:
    _write_fixture(tmp_path)
    path = tmp_path / "python/iroha_python/src/iroha_python/privacy_wallet_worker.py"
    original = '"ironwood-halo2-actions-v1": "ironwood_note_action_v1"'
    assert original in path.read_text()
    path.write_text(path.read_text().replace(original, replacement))
    assert any("additive registry" in error for error in checker.inspect_repository(tmp_path).structural_errors)
