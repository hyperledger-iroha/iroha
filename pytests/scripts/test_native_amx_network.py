"""Exercise AMX test discovery, exact execution and build separation without starting a node."""

import json
from pathlib import Path
import re
import subprocess

import pytest

from scripts import native_amx_network as gate


def test_nightly_runs_all_paid_cases_and_propagates_failure():
    workflow = (gate.ROOT / ".github/workflows/nightly_sumeragi.yml").read_text()
    job = workflow.split("\n  native_amx_network:\n", 1)[1].split("\n  mutation_gate:", 1)[0]
    assert "set -o pipefail\n          python3 scripts/native_amx_network.py | tee native-amx.log" in job
    assert "continue-on-error" not in job
    assert "path: native-amx.log" in job
    crashes = (gate.FIXTURES / "tests/native_amx_network/crashes.rs").read_text()
    cuts = re.findall(r"^crash_case!\((\w+),", crashes, re.MULTILINE)
    assert len(cuts) == 10
    assert {f"native_amx_network::crashes::{cut}" for cut in cuts} <= set(gate.REQUIRED["core_api"])


def test_delayed_prepare_and_deciding_vote_both_require_independent_qualifications():
    required = gate.REQUIRED["core_api"]
    source = (gate.FIXTURES / "tests/native_amx_network/delayed.rs").read_text()
    for name in (
        "signed_prepare_survives_bank_queue_refusal_partition_and_certified_abort",
        "signed_vote_survives_queue_refusal_partition_and_first_prepare_lag",
    ):
        assert required.count(f"native_amx_network::refusal::delayed::{name}") == 1
        assert f"fn {name}()" in source


def test_build_separates_test_tools_from_the_standard_daemons(tmp_path, monkeypatch):
    builds = {}

    def build(root, target, kind, name, *features, commit_env, local_release, jobs):
        assert not local_release and jobs == 1
        builds[name] = (kind, *features)
        output = tmp_path / name
        output.touch()
        return str(output)

    monkeypatch.setattr(gate.network, "build", build)
    monkeypatch.setattr(gate, "run_networks", lambda binaries, scratch: None)
    assert gate.main([]) == 0
    assert builds == {
        "iroha3d": ("bin",),
        "iroha3d_taira": ("bin",),
        "iroha_test_amx_crash": ("bin", "--features", "test-network-disposable-broker"),
        "iroha_test_runtime_provider_broker": ("bin", "--features", "test-network-disposable-broker"),
        "core_api": ("test",),
        "sumeragi_npos_committee_transition": ("test",),
    }


def test_local_release_reuses_the_profile_with_parallel_builds_and_exact_sources(tmp_path, monkeypatch):
    target = tmp_path.resolve()
    monkeypatch.setenv("CARGO_TARGET_DIR", str(target))
    built = []

    def cargo(command, *, cwd, **kwargs):
        assert command[command.index("--jobs") + 1] == "4"
        assert command.count("--profile") == 1
        assert command[command.index("--profile") + 1] == "local-release"
        assert "--locked" in command
        test = "--test" in command
        assert ("--no-run" in command) == test
        kind = "test" if test else "bin"
        name = command[command.index("--" + kind) + 1]
        package = cwd / ("integration_tests" if test else "crates/irohad/bins")
        source = package / ("tests" if test else "src/bin") / f"{name}.rs"
        assert source.is_file()
        binary = target / name
        binary.touch(mode=0o700)
        built.append(name)
        artifact = {"reason": "compiler-artifact", "profile": {"test": test},
                    "manifest_path": str(package / "Cargo.toml"), "executable": str(binary),
                    "target": {"kind": [kind], "name": name, "src_path": str(source)}}
        return subprocess.CompletedProcess(command, 0, stdout=json.dumps(artifact))

    monkeypatch.setattr(subprocess, "run", cargo)
    monkeypatch.setattr(gate, "run_networks", lambda binaries, scratch: None)
    assert gate.main(["--local-release", "--jobs", "4"]) == 0
    assert built == [*gate.BINARIES, *gate.REQUIRED]


def test_rejects_nonpositive_cargo_job_count():
    with pytest.raises(SystemExit) as error:
        gate.main(["--jobs", "0"])
    assert error.value.code == 2


@pytest.mark.parametrize("fault", [
    None, "missing_rotation", "missing_crash", "missing_upgrade", "zero", "ignored", "wrong", "exit"
])
def test_exact_network_verdict_for_every_discovered_case(tmp_path, monkeypatch, fault):
    monkeypatch.setenv("IROHA_TEST_SERIALIZE_NETWORKS", "1")
    monkeypatch.setenv("RUST_TEST_NOCAPTURE", "1")
    executables = {name: name for name in (*gate.BINARIES, *gate.REQUIRED)}
    extra = "native_amx_network::harness::new_regular_case"
    names = {target: [*cases, "unrelated"] for target, cases in gate.REQUIRED.items()}
    names["core_api"].append(extra)
    names["core_api"].append("child_runtime_admin::unrelated")
    if fault == "missing_upgrade":
        names["core_api"].remove(
            "child_runtime_admin::four_validators_activate_amx_and_axt_source_receipts_then_restart"
        )
    if fault == "missing_rotation":
        names[gate.network.HARNESS].pop(0)
    if fault == "missing_crash":
        names["core_api"].remove("native_amx_network::crashes::after_plan")
    runs = []

    def run(command, *, env, **kwargs):
        target = command[0]
        if "--list" in command:
            listing = "".join(f"{name}: test\n" for name in names[target])
            return subprocess.CompletedProcess(command, 0, listing, "")
        assert "--include-ignored" in command and "--test-threads=1" in command
        assert "IROHA_TEST_SERIALIZE_NETWORKS" not in env and "RUST_TEST_NOCAPTURE" not in env
        assert env["IROHA_TEST_REQUIRE_NETWORK"] == env["IROHA_FAIL_ON_SANDBOX_SKIP"] == "1"
        assert env["IROHA_TEST_NETWORK_PARALLELISM"] == "3"
        assert Path(env["IROHA_TEST_NETWORK_PERMIT_DIR"]).parent == tmp_path
        assert env["TEST_NETWORK_BIN_IROHAD_AMX_CRASH"] == "iroha_test_amx_crash"
        name = command[command.index("--exact") + 1]
        runs.append(name)
        verdict = fault if name == extra else None
        actual = "unrelated" if verdict == "wrong" else name
        ignored = int(verdict == "ignored")
        count = int(verdict != "zero")
        result = f"running {count} test\n"
        if count:
            result += f"test {actual} ... {'ignored' if ignored else 'ok'}\n"
        result += (f"test result: ok. {count - ignored} passed; 0 failed; {ignored} ignored; "
                   f"0 measured; {len(names[target]) - count} filtered out; finished in 0.01s\n")
        return subprocess.CompletedProcess(command, int(verdict == "exit"), result, "")

    monkeypatch.setattr(subprocess, "run", run)
    if fault:
        with pytest.raises(gate.native.CheckError):
            gate.run_networks(executables, tmp_path)
    else:
        gate.run_networks(executables, tmp_path)
    if fault in {"missing_rotation", "missing_crash", "missing_upgrade"}:
        assert runs == []
    else:
        assert runs == [*gate.REQUIRED["core_api"], extra, *gate.REQUIRED[gate.network.HARNESS]]
