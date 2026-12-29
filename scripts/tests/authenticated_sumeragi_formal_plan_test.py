"""Golden and adversarial tests for the immutable Sumeragi formal plan."""

from __future__ import annotations

from dataclasses import replace
import hashlib
import json
from pathlib import Path
import sys
from typing import Optional

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts"
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import authenticated_exact_source_worker as worker
import authenticated_sumeragi_formal_plan as formal


def _sha(label: str) -> str:
    return hashlib.sha256(label.encode("utf-8")).hexdigest()


def _transcript(payload: bytes) -> worker.HeldTranscript:
    return worker.HeldTranscript(
        payload=payload,
        bytes=len(payload),
        sha256=hashlib.sha256(payload).hexdigest(),
    )


def _inputs() -> formal.FormalPlanInputs:
    return formal.FormalPlanInputs(
        source_commit="7" * 40,
        source_manifest_sha256="8" * 64,
        tlapm_stdlib=formal.TLAPM_STDLIB,
        tlapm_functions_sha256=formal.TLAPM_FUNCTIONS_SHA256,
        tlapm_folds_sha256=formal.TLAPM_FOLDS_SHA256,
        tool_mappings=formal.TOOL_MAPPINGS,
    )


def _source() -> worker.SourceIdentity:
    return worker.SourceIdentity(
        commit="7" * 40,
        manifest_sha256="8" * 64,
        files=123,
        bytes=4567,
    )


def _result(stdout: Optional[bytes] = None) -> worker.HeldChildResult:
    selected = (
        f"checking\n{formal.FINAL_MARKER}\n".encode("utf-8")
        if stdout is None
        else stdout
    )
    return worker.HeldChildResult(
        returncode=0,
        stdout=_transcript(selected),
        stderr=_transcript(b"diagnostic\n"),
        naturally_exited=True,
    )


def _artifacts() -> tuple[worker.ArtifactRecord, ...]:
    return tuple(
        worker.ArtifactRecord(
            relative_path=name,
            bytes=index + 1,
            sha256=_sha(name),
            kind="file",
            link_count=1,
            executable=False,
        )
        for index, name in enumerate(formal.REQUIRED_ARTIFACTS)
    )


def test_plan_document_digest_and_fixed_command_are_golden() -> None:
    payload = (
        json.dumps(
            formal.PLAN_DOCUMENT,
            allow_nan=False,
            ensure_ascii=True,
            sort_keys=True,
            separators=(",", ":"),
        )
        + "\n"
    ).encode("utf-8")

    assert hashlib.sha256(payload).hexdigest() == formal.PLAN_SHA256
    assert formal.PLAN_SHA256 == (
        "a669fe9363d4b3b79e5b8f09fcb7df9c5f671d37ce322d0e22190f05b95daafa"
    )
    assert formal.BUNDLE_NAME == "iroha-authenticated-sumeragi-formal-inputs-v1.zip"
    assert formal.ARGV == ("/bin/bash", "ci/check_sumeragi_formal.sh")
    assert formal.CWD == "/work/source"
    assert formal.NETWORK == "none"
    assert formal.TERMINATION == "natural-exit-only"
    assert ("/private/tmp", "private-bind-of-/state/tmp-read-write") in (
        formal.REALM_LAYOUT
    )
    assert "never-install-root-lock" in formal.PLAN_DOCUMENT["custody"][
        "formal_workspace"
    ]


def test_command_environment_and_tool_paths_are_exact_and_closed() -> None:
    command = formal.FORMAL_PLAN.build_command(_source(), _inputs())
    environment = dict(command.environment)

    assert command.argv == formal.ARGV
    assert command.cwd == formal.CWD
    assert command.network == "none"
    assert command.stdout_limit == 64 * 1024 * 1024
    assert command.stderr_limit == 64 * 1024 * 1024
    assert tuple(sorted(command.environment)) == command.environment
    assert len(environment) == len(command.environment) == 53
    assert environment["IROHA_GIT_COMMIT_HASH"] == "7" * 40
    assert environment["VERGEN_GIT_SHA"] == "7" * 40
    assert environment["IROHA_RELEASE_SOURCE_MANIFEST_SHA256"] == "8" * 64
    assert environment["TLAPM_STDLIB"] == _inputs().tlapm_stdlib
    assert environment["CARGO_HOME"] == "/state/cargo-home"
    assert environment["CARGO_NET_OFFLINE"] == "true"
    assert environment["PATH"] == "/state/tool-bin:/usr/bin:/bin"
    assert environment["SUMERAGI_TLAPS_THREADS"] == "1"
    assert environment["IROHA_RELEASE_CANCEL_REQUEST_PATH"] == (
        "/state/cancel-request.json"
    )
    assert environment["CARGO"] == dict(formal.TOOL_MAPPINGS)["cargo"]
    assert environment["JAVA_BIN"] == dict(formal.TOOL_MAPPINGS)["java"]
    assert environment["TLAPM_BIN"] == dict(formal.TOOL_MAPPINGS)["tlapm"]
    assert environment["TLA2TOOLS_JAR"] == dict(formal.TOOL_MAPPINGS)["tla2tools"]
    assert environment["APALACHE_BIN"] == dict(formal.TOOL_MAPPINGS)["apalache-mc"]
    forbidden = {
        "AWS_SECRET_ACCESS_KEY",
        "GITHUB_TOKEN",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "SSH_AUTH_SOCK",
        "http_proxy",
        "https_proxy",
    }
    assert forbidden.isdisjoint(environment)


def test_plan_identity_is_recomputed_and_command_substitution_is_rejected() -> None:
    formal.FORMAL_PLAN.validate_identity()
    with pytest.raises(ValueError, match="identity differs"):
        type("DerivedFormalPlan", (formal.SumeragiFormalPlan,), {})().validate_identity()
    command = formal.FORMAL_PLAN.build_command(_source(), _inputs())
    formal.FORMAL_PLAN.validate_command(_source(), _inputs(), command)
    with pytest.raises(ValueError, match="command differs"):
        formal.FORMAL_PLAN.validate_command(
            _source(),
            _inputs(),
            replace(command, argv=("/bin/bash", "caller.sh")),
        )
    original = formal.PLAN_DOCUMENT["network"]
    try:
        formal.PLAN_DOCUMENT["network"] = "host"
        with pytest.raises(ValueError, match="identity differs"):
            formal.FORMAL_PLAN.validate_identity()
    finally:
        formal.PLAN_DOCUMENT["network"] = original


def test_all_bundle_tool_mappings_are_fixed_under_input() -> None:
    tools = dict(formal.TOOL_MAPPINGS)

    assert set(tools) == {
        "apalache-mc",
        "cargo",
        "cargo-verus",
        "java",
        "rustc",
        "rustdoc",
        "tla2tools",
        "tlapm",
        "verus",
    }
    assert all(path.startswith("/input/") for path in tools.values())
    assert tools["cargo"].endswith(
        "/1.93.1-x86_64-unknown-linux-gnu/bin/cargo"
    )
    assert tools["tlapm"] == (
        "/input/formal-tools/tlapm/"
        "3ab43c7ff31db4ced850619d4746fa4c841a7681/"
        "x86_64-linux-gnu/tlapm/bin/tlapm"
    )
    assert tools["verus"].endswith(
        "/0.2026.05.31.5dd6d83/x86-linux/verus"
    )


@pytest.mark.parametrize(
    "changed",
    (
        {"source_commit": "z" * 40},
        {"source_manifest_sha256": "0" * 63},
        {"tool_mappings": ()},
        {"tlapm_functions_sha256": "0" * 64},
        {"tlapm_folds_sha256": "0" * 64},
        {"tlapm_stdlib": formal.TLAPM_ROOT},
        {"tlapm_stdlib": f"{formal.TLAPM_STDLIB}/nested"},
        {"tlapm_stdlib": f"{formal.TLAPM_ROOT}//tlapm/lib/tlapm/stdlib"},
        {"tlapm_stdlib": f"{formal.TLAPM_STDLIB}\n"},
        {"tlapm_stdlib": "/ambient/tlapm/lib"},
    ),
)
def test_changed_source_tool_or_stdlib_claim_is_rejected(changed: object) -> None:
    with pytest.raises(ValueError):
        formal.FORMAL_PLAN.build_command(_source(), replace(_inputs(), **changed))


def test_tlapm_module_hashes_are_golden() -> None:
    assert formal.TLAPM_FUNCTIONS_SHA256 == (
        "b54ff63b7c76c327525c17c188d5f9f5e53d92f3fd701f5e2ba54f0f54391063"
    )


def test_plan_inputs_must_name_the_exact_sealed_source() -> None:
    with pytest.raises(ValueError, match="sealed snapshot"):
        formal.FORMAL_PLAN.build_command(
            replace(_source(), commit="9" * 40),
            _inputs(),
        )
    assert formal.TLAPM_FOLDS_SHA256 == (
        "aa59063fd600bb640b2ae24dc85ef770277ef5bf7955092b76b8b471790086da"
    )


def test_exact_final_marker_and_required_artifacts_pass() -> None:
    evidence = formal.FORMAL_PLAN.validate_result(_result(), _artifacts())

    assert evidence["marker"] == formal.FINAL_MARKER
    assert evidence["required_artifacts"] == list(formal.REQUIRED_ARTIFACTS)
    tree = evidence["artifact_tree"]
    assert tree["files"] == len(formal.REQUIRED_ARTIFACTS)
    assert tree["bytes"] == sum(range(1, len(formal.REQUIRED_ARTIFACTS) + 1))
    assert [record["path"] for record in tree["records"]] == sorted(
        formal.REQUIRED_ARTIFACTS
    )


@pytest.mark.parametrize(
    "mutation",
    ("extra", "bool-bytes", "tuple-records", "wrong-digest"),
)
def test_output_mapping_keys_and_nested_types_are_closed(mutation: str) -> None:
    output = dict(formal.FORMAL_PLAN.validate_result(_result(), _artifacts()))
    output["artifact_tree"] = dict(output["artifact_tree"])
    if mutation == "extra":
        output["extra"] = None
    elif mutation == "bool-bytes":
        output["artifact_tree"]["bytes"] = True
    elif mutation == "tuple-records":
        output["artifact_tree"]["records"] = tuple(
            output["artifact_tree"]["records"]
        )
    else:
        output["artifact_tree"]["sha256"] = "0" * 64

    with pytest.raises(ValueError):
        formal.FORMAL_PLAN.validate_output_mapping(output)


@pytest.mark.parametrize(
    "result",
    (
        replace(_result(), returncode=1),
        replace(_result(), naturally_exited=False),
        _result(b"no marker\n"),
        _result(f"{formal.FINAL_MARKER}\ntrailing\n".encode("utf-8")),
        _result(f"{formal.FINAL_MARKER}\n{formal.FINAL_MARKER}\n".encode("utf-8")),
        _result(f"{formal.FINAL_MARKER}\r\n".encode("utf-8")),
        _result(f"{formal.FINAL_MARKER}\0\n".encode("utf-8")),
        _result(b"\xff\n"),
        replace(
            _result(),
            stderr=_transcript(f"{formal.FINAL_MARKER}\n".encode("utf-8")),
        ),
        replace(
            _result(),
            stdout=worker.HeldTranscript(
                bytearray(f"{formal.FINAL_MARKER}\n".encode("utf-8")),
                len(formal.FINAL_MARKER.encode("utf-8")) + 1,
                hashlib.sha256(
                    f"{formal.FINAL_MARKER}\n".encode("utf-8")
                ).hexdigest(),
            ),
        ),
    ),
)
def test_noncanonical_or_nonfinal_marker_is_rejected(
    result: worker.HeldChildResult,
) -> None:
    with pytest.raises(ValueError):
        formal.FORMAL_PLAN.validate_result(result, _artifacts())


def test_extra_ordinary_artifact_is_included_in_bounded_tree() -> None:
    extra = worker.ArtifactRecord(
        relative_path="multilane_apalache/run-1.log",
        bytes=11,
        sha256=_sha("extra"),
        kind="file",
        link_count=1,
        executable=False,
    )

    evidence = formal.FORMAL_PLAN.validate_result(_result(), (*_artifacts(), extra))

    assert evidence["artifact_tree"]["files"] == len(_artifacts()) + 1


@pytest.mark.parametrize(
    "artifacts",
    (
        (),
        _artifacts()[1:],
        (*_artifacts(), _artifacts()[0]),
        (replace(_artifacts()[0], kind="link"), *_artifacts()[1:]),
        (replace(_artifacts()[0], link_count=2), *_artifacts()[1:]),
        (replace(_artifacts()[0], executable=True), *_artifacts()[1:]),
        (replace(_artifacts()[0], bytes=0), *_artifacts()[1:]),
        (
            replace(
                _artifacts()[0],
                bytes=formal.MAX_SINGLE_ARTIFACT_BYTES + 1,
            ),
            *_artifacts()[1:],
        ),
        (replace(_artifacts()[0], sha256="0" * 63), *_artifacts()[1:]),
        (replace(_artifacts()[0], relative_path="../escape"), *_artifacts()[1:]),
        (replace(_artifacts()[0], relative_path="/absolute"), *_artifacts()[1:]),
        (replace(_artifacts()[0], relative_path="double//slash"), *_artifacts()[1:]),
        (replace(_artifacts()[0], relative_path="back\\slash"), *_artifacts()[1:]),
        (replace(_artifacts()[0], relative_path="line\nbreak"), *_artifacts()[1:]),
    ),
)
def test_missing_duplicate_link_special_or_oversized_artifact_is_rejected(
    artifacts: tuple[worker.ArtifactRecord, ...],
) -> None:
    with pytest.raises(ValueError):
        formal.FORMAL_PLAN.validate_result(_result(), artifacts)


def test_new_modules_have_no_public_runner_or_process_transport_surface() -> None:
    sources = [
        (SCRIPTS / "authenticated_exact_source_worker.py").read_text(
            encoding="utf-8"
        ),
        (SCRIPTS / "authenticated_sumeragi_formal_plan.py").read_text(
            encoding="utf-8"
        ),
    ]
    forbidden = (
        "arg" + "parse",
        "sub" + "process",
        "def main" + "(",
        "if __" + "name__",
        "os." + "fo" + "rk",
        "os." + "ex" + "ec",
        "Pop" + "en" + "(",
        "url" + "lib",
        "import sock" + "et",
        "requ" + "ests." + "get",
    )

    for source in sources:
        assert not source.startswith("#!")
        for fragment in forbidden:
            assert fragment not in source
    worker_public_functions = {
        name
        for name, value in vars(worker).items()
        if callable(value) and getattr(value, "__module__", None) == worker.__name__
    }
    assert "drive_for_test" not in worker_public_functions
    assert "main" not in worker_public_functions
    assert "_drive_for_test" in worker_public_functions


def test_existing_public_formal_preflight_remains_pending_only() -> None:
    source = (SCRIPTS / "run_authenticated_sumeragi_formal.py").read_text(
        encoding="utf-8"
    )

    assert "Accept only the exact checked pending record; no qualified path exists." in source
    assert "qualified formal inputs are unsupported until the authenticated" in source
    assert "TODO: Add a separately reviewed isolated executor" in source
    assert "authenticated_sumeragi_formal_plan" not in source
    assert "authenticated_exact_source_worker" not in source
