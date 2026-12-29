"""Static guards keeping current runtimes behind their original blockers."""

from __future__ import annotations

import json
from pathlib import Path
import sys


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import linux_isolation_contract as CONTRACT  # noqa: E402


def _source(relative: str) -> str:
    return (ROOT / relative).read_text(encoding="utf-8")


def test_paired_runner_still_fails_before_host_or_session_activity() -> None:
    source = _source("scripts/run_paired_cargo_profiles.py")
    validation = source[source.index("def _validate_run_inputs(") :]
    blocker = validation.index("raise ValueError(KERNEL_ISOLATION_ERROR)")

    assert (
        'KERNEL_ISOLATION_ERROR = "profile_evidence.kernel_write_isolation_unavailable"'
        in source
    )
    assert "REPORT_SCHEMA_VERSION = 4" in source
    assert validation.index("authenticated.load_qualification(") < blocker
    assert blocker < validation.index("_paired_host_identity()")
    assert blocker < validation.index("_canonical_directory(")
    assert "linux_isolation_contract" not in source


def test_paired_comparator_keeps_schema_v4_unconditionally_diagnostic() -> None:
    source = _source("scripts/compare_cargo_profiles.py")
    finding = source.index('"code": UNQUALIFIED_KERNEL_ISOLATION_CODE')

    assert "PAIRED_SCHEMA_VERSION = 4" in source
    assert (
        '"profile_evidence.kernel_write_isolation_unavailable"' in source
    )
    assert "schema v4 has no such field and is therefore unconditionally diagnostic" in source
    assert finding < source.index("findings.sort(", finding)
    assert "linux_isolation_contract" not in source


def test_formal_fuzz_and_nexus_v1_handoffs_remain_data_only_blocked() -> None:
    for relative in (
        "scripts/authenticated_formal_fuzz_handoff.py",
        "scripts/authenticated_nexus_handoff.py",
    ):
        source = _source(relative)
        assert "HANDOFF_SCHEMA_VERSION = 1" in source
        assert 'KERNEL_BLOCKER = "kernel_write_isolation_unavailable"' in source
        assert '"blockers": [KERNEL_BLOCKER]' in source
        assert '"status": "blocked"' in source
        assert "linux_isolation_contract" not in source


def test_pending_runners_remain_execution_free_and_do_not_import_new_contract() -> None:
    required = {
        "scripts/run_authenticated_sumeragi_formal.py": (
            '"qualification": "pending"',
            '"cargo_started": False',
            '"network_started": False',
            '"workload_started": False',
            '"status": "blocked"',
        ),
        "scripts/run_authenticated_fuzz.py": (
            '"qualification": "pending"',
            '"cargo_started": False',
            '"network_started": False',
            '"workload_started": False',
            '"status": "blocked"',
        ),
        "scripts/run_authenticated_nexus_pr.py": (
            'record.get("qualification") == "qualified"',
            'raise ValueError("qualified Nexus inputs are unsupported until executor review")',
            '"cargo_started": False',
            '"network_started": False',
            '"workload_started": False',
            '"status": "blocked"',
        ),
    }
    for relative, fragments in required.items():
        source = _source(relative)
        for fragment in fragments:
            assert fragment in source, (relative, fragment)
        assert "linux_isolation_contract" not in source


def test_no_workflow_or_existing_runtime_references_pending_provision() -> None:
    forbidden = "linux_isolation_qualification.json"
    roots = (ROOT / ".github/workflows", ROOT / "scripts")
    references = []
    for search_root in roots:
        for candidate in search_root.rglob("*"):
            if (
                candidate.is_file()
                and candidate.suffix in {".py", ".yml", ".yaml", ".sh"}
                and candidate
                not in {
                    Path(__file__),
                    ROOT / "scripts/linux_isolation_contract.py",
                    ROOT / "scripts/tests/linux_isolation_contract_test.py",
                }
            ):
                try:
                    source = candidate.read_text(encoding="utf-8")
                except UnicodeDecodeError:
                    continue
                if forbidden in source:
                    references.append(candidate.relative_to(ROOT).as_posix())
    assert references == []


def test_pending_provision_record_is_exact_and_cannot_authorize() -> None:
    path = ROOT / "ci/linux_isolation_qualification.json"
    document = json.loads(path.read_text(encoding="utf-8"))
    assert CONTRACT.validate_pending_qualification(document) == document
    assert document["qualification"] == "pending"
    assert document["reason"] == CONTRACT.KERNEL_BLOCKER

    try:
        CONTRACT.authorize_execution(document)
    except CONTRACT.KernelIsolationUnavailable as error:
        assert str(error) == CONTRACT.KERNEL_BLOCKER
    else:
        raise AssertionError("provision-only data unexpectedly authorized execution")


def test_contract_module_contains_no_process_network_or_runtime_surface() -> None:
    source = _source("scripts/linux_isolation_contract.py")
    forbidden_imports = (
        "import os",
        "import socket",
        "import subprocess",
        "import urllib",
        "from os ",
        "from socket ",
        "from subprocess ",
    )
    assert not any(fragment in source for fragment in forbidden_imports)
    assert "def authorize_execution" in source
    assert "_unavailable()" in source[source.index("def authorize_execution") :]
