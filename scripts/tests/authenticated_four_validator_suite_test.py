"""Adversarial fake-process tests for the authenticated four-validator suite."""

from __future__ import annotations

import importlib.util
import json
import os
import stat
import sys
from pathlib import Path
from typing import Any

import pytest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "authenticated_four_validator_suite.py"
SPEC = importlib.util.spec_from_file_location("authenticated_four_validator_suite", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
SUITE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = SUITE
SPEC.loader.exec_module(SUITE)


def _executable(path: Path, source: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f"#!{sys.executable}\n{source}", encoding="utf-8")
    path.chmod(0o700)
    return path


def _fake_cargo(
    path: Path, invocation_log: Path, *, fail_on_argument: str | None = None
) -> Path:
    tests = repr(SUITE.TESTS)
    marker = repr(SUITE.NATIVE_GROUPED_MARKER)
    harness = f'''import json, os, pathlib, sys
log = pathlib.Path({str(invocation_log)!r})
with log.open("a", encoding="utf-8") as output:
    output.write(json.dumps({{"kind": "harness", "argv": sys.argv[1:]}}) + "\\n")
required = {{
    "IROHA_MULTILANE_RELEASE_MODE": "1",
    "IROHA_NATIVE_AMX_SOAK_ITERATIONS": "10",
    "IROHA_TEST_ALLOW_REENTRANT_BUILD": "0",
    "IROHA_TEST_NETWORK_START_ATTEMPTS": "1",
    "IROHA_TEST_REQUIRE_NETWORK": "1",
    "IROHA_TEST_SKIP_BUILD": "1",
    "RUST_TEST_THREADS": "1",
}}
for name, expected in required.items():
    if os.environ.get(name) != expected:
        raise SystemExit(f"bad sealed environment: {{name}}")
for name in ("IROHA_RUN_IGNORED", "IROHA_RELEASE_PREBUILT_MANIFEST_SHA256", "NORITO_SKIP_BINDINGS_SYNC"):
    if name in os.environ:
        raise SystemExit(f"ambient control leaked: {{name}}")
target = pathlib.Path(sys.argv[0]).name
inventory = [test for candidate, test in {tests} if candidate == target]
if sys.argv[1:4] == ["--list", "--format", "terse"]:
    for test in inventory:
        print(f"{{test}}: test")
    raise SystemExit(0)
if sys.argv[1:5] == ["--list", "--ignored", "--format", "terse"]:
    raise SystemExit(0)
test = sys.argv[1]
if test not in inventory or sys.argv[2:] != ["--exact", "--show-output", "--test-threads=1"]:
    raise SystemExit("unexpected exact-test argv")
print("running 1 test")
if test in ({tests}[0][1], {tests}[3][1]):
    print(f"[multilane-release-gate] started: {{test}}")
    print(f"[multilane-release-gate] completed: {{test}}")
if test == {tests}[3][1]:
    print({marker})
print(f"test {{test}} ... ok")
print("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 91 filtered out; finished in 0.01s")
'''
    source = f'''import json, os, pathlib, sys
log = pathlib.Path({str(invocation_log)!r})
with log.open("a", encoding="utf-8") as output:
    output.write(json.dumps({{"kind": "cargo", "argv": sys.argv[1:]}}) + "\\n")
target = pathlib.Path(os.environ["CARGO_TARGET_DIR"])
release = target / "release"
release.mkdir(parents=True, exist_ok=True)
args = sys.argv[1:]
if {fail_on_argument!r} is not None and {fail_on_argument!r} in args:
    raise SystemExit(9)
if "--bin" in args:
    name = args[args.index("--bin") + 1]
    program = release / name
    program.write_text("#!{sys.executable}\\nraise SystemExit(0)\\n", encoding="utf-8")
    program.chmod(0o700)
    raise SystemExit(0)
name = args[args.index("--test") + 1]
deps = release / "deps"
deps.mkdir(exist_ok=True)
executable = deps / f"{{name}}-0123456789abcdef"
executable.write_text("#!{sys.executable}\\n" + {harness!r}, encoding="utf-8")
executable.chmod(0o700)
print(json.dumps({{
    "reason": "compiler-artifact",
    "target": {{"name": name, "kind": ["test"]}},
    "profile": {{"test": True}},
    "executable": str(executable.resolve()),
}}))
'''
    return _executable(path, source)


def _fixture(
    tmp_path: Path, *, fail_on_argument: str | None = None
) -> tuple[Path, Path, Path, Path, Path]:
    snapshot = tmp_path / "snapshot"
    target = tmp_path / "target"
    state = tmp_path / "state"
    transcripts = tmp_path / "transcripts"
    for directory in (snapshot, target, state, transcripts):
        directory.mkdir(mode=0o700)
    log = tmp_path / "invocations.jsonl"
    cargo = _fake_cargo(
        tmp_path / "fake-cargo", log, fail_on_argument=fail_on_argument
    )
    return cargo, snapshot, target, state, transcripts


def _execute(
    tmp_path: Path, *, checkpoint: Any | None = None
) -> tuple[dict[str, Any], Path, Path]:
    cargo, snapshot, target, state, transcripts = _fixture(tmp_path)
    evidence: dict[str, Any] = {"valid": False}
    counter = 0

    def default_checkpoint() -> dict[str, Any]:
        nonlocal counter
        counter += 1
        return {"counter": counter}

    SUITE.execute_suite(
        cargo=cargo,
        snapshot=snapshot,
        target_dir=target,
        state=state,
        transcript_root=transcripts,
        base_environment={
            "CARGO_TARGET_DIR": str(target),
            "PATH": os.environ.get("PATH", os.defpath),
            "IROHA_RUN_IGNORED": "1",
            "IROHA_RELEASE_PREBUILT_MANIFEST_SHA256": "attacker",
            "NORITO_SKIP_BINDINGS_SYNC": "1",
        },
        checkpoint=checkpoint or default_checkpoint,
        evidence=evidence,
    )
    return evidence, tmp_path / "invocations.jsonl", state


def test_fixed_suite_executes_exact_build_and_harness_inventory(tmp_path: Path) -> None:
    evidence, log, state = _execute(tmp_path)
    assert evidence["schema"] == SUITE.EVIDENCE_SCHEMA
    assert evidence["suite"] == SUITE.SUITE_NAME
    assert evidence["expected_runs"] == 4
    assert evidence["passed_runs"] == 4
    assert evidence["failed_runs"] == 0
    assert evidence["skipped_runs"] == 0
    assert [tuple(item["argv"]) for item in evidence["builds"]] == list(
        SUITE.BUILD_COMMANDS
    )
    assert [(item["target"], item["test"]) for item in evidence["tests"]] == list(
        SUITE.TESTS
    )
    assert len(evidence["bundle"]["executables"]) == 5
    assert {item["logical_name"] for item in evidence["bundle"]["executables"]} == {
        "iroha3d",
        "iroha",
        "kagami",
        "nexus_and_streaming",
        "native_amx_routing",
    }
    assert len(evidence["receipts"]) == 36
    assert evidence["receipts"][0]["previous_sha256"] == "0" * 64
    for previous, current in zip(evidence["receipts"], evidence["receipts"][1:]):
        assert current["previous_sha256"] == previous["sha256"]
    invocations = [json.loads(line) for line in log.read_text().splitlines()]
    assert len([item for item in invocations if item["kind"] == "cargo"]) == 5
    harness = [item["argv"] for item in invocations if item["kind"] == "harness"]
    assert len(harness) == 12
    for index, (_, test) in enumerate(SUITE.TESTS):
        assert harness[index * 3] == ["--list", "--format", "terse"]
        assert harness[index * 3 + 1] == ["--list", "--ignored", "--format", "terse"]
        assert harness[index * 3 + 2] == [
            test,
            "--exact",
            "--show-output",
            "--test-threads=1",
        ]
    transcript_paths = {
        Path(record[f"{stream}_path"])
        for record in [*evidence["builds"], *(
            phase
            for test in evidence["tests"]
            for phase in (test["ordinary"], test["ignored"], test["exact"])
        )]
        for stream in ("stdout", "stderr")
    }
    assert len(transcript_paths) == 34
    assert all(path.is_file() and stat.S_IMODE(path.stat().st_mode) == 0o400 for path in transcript_paths)
    bundle = state / "four-validator-executables"
    assert stat.S_IMODE(bundle.stat().st_mode) == 0o500
    assert all(
        stat.S_IMODE((bundle / name).stat().st_mode) == 0o500
        for name in ("iroha3d", "iroha", "kagami", "nexus_and_streaming", "native_amx_routing")
    )


def test_output_overflow_is_drained_then_rejected_without_signalling(tmp_path: Path) -> None:
    marker = tmp_path / "natural-exit"
    child = _executable(
        tmp_path / "child",
        f"import os, pathlib\nos.write(1, b'x' * 100000)\npathlib.Path({str(marker)!r}).write_text('done')\n",
    )
    with pytest.raises(ValueError, match="transcript exceeded"):
        SUITE.run_bounded_child(
            [str(child)],
            cwd=tmp_path,
            environment={"PATH": os.environ.get("PATH", os.defpath)},
            stdout_limit=17,
            stderr_limit=17,
            soft_timeout_seconds=10,
            transcript_prefix=tmp_path / "overflow",
        )
    assert marker.read_text() == "done"
    assert (tmp_path / "overflow.stdout").stat().st_size == 17
    source = SCRIPT.read_text(encoding="utf-8")
    for forbidden in ("os.kill", "process.kill", "process.terminate", "signal.SIG"):
        assert forbidden not in source


def test_soft_timeout_waits_for_natural_exit_then_fails(tmp_path: Path) -> None:
    marker = tmp_path / "soft-timeout-natural-exit"
    child = _executable(
        tmp_path / "slow-child",
        "import pathlib, time\n"
        "time.sleep(0.05)\n"
        f"pathlib.Path({str(marker)!r}).write_text('done')\n",
    )
    with pytest.raises(ValueError, match="soft deadline.*exited naturally"):
        SUITE.run_bounded_child(
            [str(child)],
            cwd=tmp_path,
            environment={"PATH": os.environ.get("PATH", os.defpath)},
            stdout_limit=17,
            stderr_limit=17,
            soft_timeout_seconds=0.001,
            transcript_prefix=tmp_path / "soft-timeout",
        )
    assert marker.read_text() == "done"


def test_build_failure_is_invalid_and_closes_sealed_transcripts(tmp_path: Path) -> None:
    cargo, snapshot, target, state, transcripts = _fixture(
        tmp_path, fail_on_argument="iroha"
    )
    evidence: dict[str, Any] = {"valid": False}
    with pytest.raises(ValueError, match="fixed suite build 1 failed with 9"):
        SUITE.execute_suite(
            cargo=cargo,
            snapshot=snapshot,
            target_dir=target,
            state=state,
            transcript_root=transcripts,
            base_environment={
                "CARGO_TARGET_DIR": str(target),
                "PATH": os.environ.get("PATH", os.defpath),
            },
            checkpoint=lambda: {"stable": True},
            evidence=evidence,
        )
    assert evidence["valid"] is False
    assert [item["returncode"] for item in evidence["builds"]] == [0, 9]
    assert evidence["passed_runs"] == 0
    assert not (state / "four-validator-executables").exists()
    assert len(list(transcripts.iterdir())) == 4
    assert all(
        stat.S_IMODE(path.stat().st_mode) == 0o400
        for path in transcripts.iterdir()
    )


def _artifact(path: Path, target_name: str, **changes: Any) -> bytes:
    value: dict[str, Any] = {
        "reason": "compiler-artifact",
        "target": {"name": target_name, "kind": ["test"]},
        "profile": {"test": True},
        "executable": str(path),
    }
    value.update(changes)
    return (json.dumps(value) + "\n").encode()


def test_json_discovery_accepts_one_exact_canonical_executable(tmp_path: Path) -> None:
    target = tmp_path / "target"
    executable = _executable(
        target / "release" / "deps" / "nexus_and_streaming-abcd", "raise SystemExit(0)\n"
    )
    assert SUITE.discover_test_executable(
        _artifact(executable, "nexus_and_streaming"),
        target="nexus_and_streaming",
        target_dir=target,
    ) == executable


@pytest.mark.parametrize("mutation", ("duplicate", "relative", "wrong-target", "wrong-kind", "escape"))
def test_json_discovery_rejects_ambiguity_and_path_attacks(
    tmp_path: Path, mutation: str
) -> None:
    target = tmp_path / "target"
    executable = _executable(
        target / "release" / "deps" / "nexus_and_streaming-abcd", "raise SystemExit(0)\n"
    )
    payload = _artifact(executable, "nexus_and_streaming")
    if mutation == "duplicate":
        payload += payload
    elif mutation == "relative":
        payload = _artifact(Path("relative"), "nexus_and_streaming")
    elif mutation == "wrong-target":
        payload = _artifact(executable, "other")
    elif mutation == "wrong-kind":
        payload = _artifact(
            executable,
            "nexus_and_streaming",
            target={"name": "nexus_and_streaming", "kind": ["bin"]},
        )
    else:
        payload = _artifact(
            _executable(tmp_path / "escape", "raise SystemExit(0)\n"),
            "nexus_and_streaming",
        )
    with pytest.raises(ValueError):
        SUITE.discover_test_executable(
            payload, target="nexus_and_streaming", target_dir=target
        )


def test_json_discovery_rejects_symlink_and_hardlink_artifacts(tmp_path: Path) -> None:
    target = tmp_path / "target"
    deps = target / "release" / "deps"
    real = _executable(deps / "real", "raise SystemExit(0)\n")
    symlink = deps / "nexus_and_streaming-symlink"
    try:
        symlink.symlink_to(real.name)
    except OSError:
        pytest.skip("host cannot create symlinks")
    with pytest.raises(ValueError):
        SUITE.discover_test_executable(
            _artifact(symlink, "nexus_and_streaming"),
            target="nexus_and_streaming",
            target_dir=target,
        )
    symlink.unlink()
    hardlink = deps / "nexus_and_streaming-hardlink"
    os.link(real, hardlink)
    with pytest.raises(ValueError, match="singly linked"):
        SUITE.discover_test_executable(
            _artifact(hardlink, "nexus_and_streaming"),
            target="nexus_and_streaming",
            target_dir=target,
        )


@pytest.mark.parametrize(
    "replacement",
    (
        "running 0 tests",
        "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.1s",
        "developer opt-out",
    ),
)
def test_exact_transcript_parser_rejects_zero_skip_weakening(replacement: str) -> None:
    test = SUITE.TESTS[0][1]
    valid = "\n".join(
        (
            "running 1 test",
            f"[multilane-release-gate] started: {test}",
            f"[multilane-release-gate] completed: {test}",
            f"test {test} ... ok",
            "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.1s",
        )
    ).encode()
    payload = valid.replace(
        b"running 1 test" if replacement == "running 0 tests" else (
            b"test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.1s"
            if replacement.startswith("test result") else b"test result: ok."
        ),
        replacement.encode(),
        1,
    )
    result = SUITE.ChildResult(
        0,
        payload,
        b"",
        Path("stdout"),
        Path("stderr"),
        len(payload),
        0,
        "a" * 64,
        "b" * 64,
        -1,
        -1,
        (),
        (),
    )
    with pytest.raises(ValueError):
        SUITE._validate_test_transcript(test, result)


def test_held_bundle_directory_detects_path_replacement(tmp_path: Path) -> None:
    cargo, snapshot, target, state, transcripts = _fixture(tmp_path)
    evidence: dict[str, Any] = {"valid": False}
    calls = 0

    def checkpoint() -> dict[str, Any]:
        nonlocal calls
        calls += 1
        if calls == 11:
            bundle = state / "four-validator-executables"
            bundle.rename(state / "moved-bundle")
            bundle.mkdir(mode=0o500)
        return {"counter": calls}

    with pytest.raises(ValueError, match="bundle changed identity"):
        SUITE.execute_suite(
            cargo=cargo,
            snapshot=snapshot,
            target_dir=target,
            state=state,
            transcript_root=transcripts,
            base_environment={
                "CARGO_TARGET_DIR": str(target),
                "PATH": os.environ.get("PATH", os.defpath),
            },
            checkpoint=checkpoint,
            evidence=evidence,
        )
    assert evidence["valid"] is False
    assert evidence["passed_runs"] == 0


def test_held_transcript_detects_path_replacement(tmp_path: Path) -> None:
    cargo, snapshot, target, state, transcripts = _fixture(tmp_path)
    evidence: dict[str, Any] = {"valid": False}
    calls = 0

    def checkpoint() -> dict[str, Any]:
        nonlocal calls
        calls += 1
        if calls == 2:
            replacement = transcripts / "replacement"
            replacement.write_bytes(b"forged transcript")
            os.replace(replacement, transcripts / "build-00.stdout")
        return {"counter": calls}

    with pytest.raises(ValueError, match="stdout transcript changed identity"):
        SUITE.execute_suite(
            cargo=cargo,
            snapshot=snapshot,
            target_dir=target,
            state=state,
            transcript_root=transcripts,
            base_environment={
                "CARGO_TARGET_DIR": str(target),
                "PATH": os.environ.get("PATH", os.defpath),
            },
            checkpoint=checkpoint,
            evidence=evidence,
        )
    assert evidence["valid"] is False
