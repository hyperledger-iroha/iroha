"""Focused coverage for source-isolated release component retention."""

import importlib.util
import inspect
import os
import sys
from pathlib import Path

import pytest

from pytests.scripts import sumeragi_v2_release_receipt_test as receipt


def _load_bootstrap_module() -> object:
    bootstrap_path = (
        receipt.ROOT_DIR / "scripts" / "bootstrap_sumeragi_v2_release.py"
    )
    spec = importlib.util.spec_from_file_location(
        "release_receipt_replay_strictness_bootstrap",
        bootstrap_path,
    )
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def test_replay_requires_outer_result_and_explicit_retained_paths(
    tmp_path: Path,
) -> None:
    """Reject evidence-local replay defaults and require authenticated paths."""

    bootstrap = _load_bootstrap_module()
    evidence = tmp_path / "evidence"
    evidence.mkdir(mode=0o700)
    evidence_fd = os.open(
        evidence,
        os.O_RDONLY | getattr(os, "O_DIRECTORY", 0),
    )
    try:
        with pytest.raises(
            bootstrap.BootstrapError,
            match="protected outer release result is unavailable",
        ):
            bootstrap._retained_release_layout(
                evidence,
                evidence_fd,
                candidate=tmp_path / "candidate",
                authenticated_environment={},
            )
    finally:
        os.close(evidence_fd)

    required_parameters = {
        bootstrap._validate_terminal_receipt: ("release_runner", "receipt_path"),
        bootstrap._validate_retained_source: (
            "release_runner",
            "sealed_identity_path",
        ),
    }
    for function, parameter_names in required_parameters.items():
        signature = inspect.signature(function)
        for parameter_name in parameter_names:
            assert (
                signature.parameters[parameter_name].default
                is inspect.Parameter.empty
            )


def test_private_runtime_inventory_schema_binds_framework_configuration(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Accept schema 2 only when its exact framework configuration is bound."""

    module = receipt.load_writer_module()
    runtime_root = tmp_path / "runtime"

    def inventory(schema_version: int) -> dict[str, object]:
        return {
            "format": "iroha-sumeragi-v2-private-runtime",
            "schema_version": schema_version,
            "runtime_root": str(runtime_root),
            "record_count": 0,
            "file_bytes": 0,
            "records": [],
            "source_disclosure": "withheld",
            "input_record_count": 0,
            "input_file_bytes": 0,
            "input_records": [],
        }

    legacy = inventory(1)
    assert module._validate_private_runtime_inventory_identity(
        legacy, module._canonical_json(legacy), runtime_root=runtime_root
    ) == 1

    framework_configuration = {"reviewed": "framework-runtime-v2"}

    def validate_framework_configuration(value: object) -> object:
        if value != framework_configuration:
            raise module.ReceiptError(
                "framework Python configuration identity is wrong"
            )
        return value

    monkeypatch.setattr(
        module,
        "_framework_python_configuration",
        validate_framework_configuration,
    )
    framework = inventory(2)
    framework["framework_runtime"] = framework_configuration
    assert module._validate_private_runtime_inventory_identity(
        framework,
        module._canonical_json(framework),
        runtime_root=runtime_root,
    ) == 2

    invalid_documents = []
    schema_one_with_framework = inventory(1)
    schema_one_with_framework["framework_runtime"] = framework_configuration
    invalid_documents.append(schema_one_with_framework)
    invalid_documents.append(inventory(2))
    dedicated_framework_archive = dict(framework)
    dedicated_framework_archive["format"] = (
        "iroha-sumeragi-v2-private-framework-python-runtime"
    )
    invalid_documents.append(dedicated_framework_archive)
    wrong_framework = dict(framework)
    wrong_framework["framework_runtime"] = {"reviewed": "substituted"}
    invalid_documents.append(wrong_framework)

    for document in invalid_documents:
        with pytest.raises(module.ReceiptError):
            module._validate_private_runtime_inventory_identity(
                document,
                module._canonical_json(document),
                runtime_root=runtime_root,
            )


def test_run_writer_copies_declared_components_and_fails_closed(
    tmp_path: Path,
) -> None:
    """Retain declared components and reject missing or symlinked sources."""
    evidence = receipt.make_evidence(tmp_path)
    writer = receipt.fixture_writer(tmp_path)
    source_root = writer.parent.parent
    checker = (
        source_root
        / "scripts"
        / "formal"
        / "check_sumeragi_v2_proof_ledger.py"
    )
    component_name = "sumeragi_v2_proof_ledger_source_seal_contracts.py"
    checker_source = checker.read_text(encoding="utf-8")
    assert checker_source.count("_CHECKER_COMPONENT_FILES = ()") == 1
    checker.write_text(
        checker_source.replace(
            "_CHECKER_COMPONENT_FILES = ()",
            f'_CHECKER_COMPONENT_FILES = ("{component_name}",)',
        ),
        encoding="utf-8",
    )
    component = checker.with_name(component_name)
    component.write_text("# isolated checker component\n", encoding="utf-8")

    result = receipt.run_writer(
        evidence, receipt.terminal_output_path(evidence), writer
    )

    assert result.returncode == 0, result.stderr
    release_root = evidence["release_root"]
    assert isinstance(release_root, Path)
    retained = release_root / "scripts" / "formal" / component_name
    assert retained.read_bytes() == component.read_bytes()

    receipt_components = receipt.release_receipt_writer_components(source_root)
    assert receipt_components == (
        Path("scripts/write_sumeragi_v2_release_receipt_formal_artifacts.py"),
        Path("scripts/write_sumeragi_v2_release_receipt_corridor_log.py"),
        Path("scripts/write_sumeragi_v2_release_receipt_gate_evidence.py"),
        Path("scripts/write_sumeragi_v2_release_receipt_publication.py"),
    )
    receipt_component = source_root / receipt_components[0]
    receipt_component_bytes = receipt_component.read_bytes()
    receipt_component.unlink()
    missing = receipt.run_writer(
        evidence, receipt.terminal_output_path(evidence), writer
    )
    assert missing.returncode != 0
    assert "release receipt component is unavailable" in missing.stderr

    external_component = tmp_path / "substituted-receipt-component.py"
    external_component.write_bytes(receipt_component_bytes)
    try:
        receipt_component.symlink_to(external_component)
    except (NotImplementedError, OSError) as error:
        pytest.fail(f"release test host cannot exercise symlink rejection: {error}")
    substituted = receipt.run_writer(
        evidence, receipt.terminal_output_path(evidence), writer
    )
    assert substituted.returncode != 0
    assert "release receipt component is unavailable" in substituted.stderr
    receipt_component.unlink()
    receipt_component.write_bytes(receipt_component_bytes)

    digest_bound = source_root / receipt_components[2]
    digest_bound_bytes = digest_bound.read_bytes()
    digest_bound.write_bytes(digest_bound_bytes + b"\n# substituted\n")
    wrong_digest = receipt.run_writer(
        evidence, receipt.terminal_output_path(evidence), writer
    )
    assert wrong_digest.returncode != 0
    assert "release receipt component has the wrong digest" in wrong_digest.stderr
    digest_bound.write_bytes(digest_bound_bytes)

    component.unlink()
    with pytest.raises(
        FileNotFoundError, match="proof-ledger checker component is unavailable"
    ):
        receipt.run_writer(
            evidence, receipt.terminal_output_path(evidence), writer
        )
