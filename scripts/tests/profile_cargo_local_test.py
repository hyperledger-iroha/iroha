"""Local profiler preserves warm targets and reports actual Cargo/child evidence."""

import json
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
from types import SimpleNamespace

import pytest


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import profile_cargo_local as local
import profile_cargo_build as api
import check_cargo_target_owner as owner


def test_cargo_arguments_keep_native_parallelism_and_compile_only_tests():
    arguments = local.cargo_arguments(["--", "test", "-p", "owner", "--lib"], None)
    assert arguments == ["test", "-p", "owner", "--lib", "--locked", "--offline",
                         "--message-format=json", "--timings", "--no-run"]
    assert local.cargo_arguments(["check"], 4)[-2:] == ["--jobs", "4"]


@pytest.mark.parametrize("arguments", [["run"], ["check", "--config=x"],
    ["check", "--target-dir", "elsewhere"], ["test", "--", "filter"],
    ["check", "--message-format=json"], ["check", "-j2"], ["check", "--help"],
    ["build", "-h"], ["test", "--list"], ["check", "--version"],
    ["check", "--build-dir=elsewhere"]])
def test_cargo_arguments_reject_ambiguous_measurement_controls(arguments):
    with pytest.raises(ValueError):
        local.cargo_arguments(arguments, 3)


def test_phase_times_and_summary_keep_failed_or_rebuilt_samples():
    phases = local.phase_times('ordinary stderr\n[cargo-fast-timings] '
        '{"cargo_seconds": 2}\n')
    assert phases == {"cargo_seconds": 2}
    samples = [{**phases, "elapsed_seconds": value, "returncode": code, "compiled": compiled}
               for value, code, compiled in ((20, 0, 0), (30, 1, 2))]
    result = local.summarize(samples)
    assert result["elapsed_seconds"] == {"median": 25, "worst": 30}
    assert not result["all_successful"] and not result["zero_rebuilt_artifacts"]
    assert local.summarize([]) == {}


@pytest.mark.parametrize("record", ["", '[cargo-fast-timings] {}',
    '[cargo-fast-timings] {"cargo_seconds": -1}',
    '[cargo-fast-timings] {"cargo_seconds": true}',
    '[cargo-fast-timings] {"cargo_seconds": NaN}',
    '[cargo-fast-timings] {"cargo_seconds": 1, "preflight_before_seconds": 1}',
    '[cargo-fast-timings] {"cargo_seconds": 1}\n[cargo-fast-timings] {"cargo_seconds": 2}'])
def test_phase_times_reject_missing_or_invalid_evidence(record):
    with pytest.raises(ValueError):
        local.phase_times(record)


def test_private_instrument_reuse_refuses_links_and_content_changes(tmp_path):
    directory = local.private_directory(tmp_path / "state")
    path = directory / "instrument"
    local.pinned_file(path, b"original", 0o400)
    before = path.stat()
    local.pinned_file(path, b"original", 0o400)
    assert path.stat().st_mtime_ns == before.st_mtime_ns
    with pytest.raises(ValueError, match="changed"):
        local.pinned_file(path, b"changed", 0o400)
    link = directory / "link"
    link.symlink_to(path)
    with pytest.raises(ValueError, match="changed"):
        local.pinned_file(link, b"original", 0o400)
    with pytest.raises(ValueError, match="unsafe"):
        local.private_directory(link)
    size = local.target_size(directory)
    assert size["files"] == 1 and size["bytes"] == len(b"original")
    assert size["vanished_entries"] == 0


def test_cache_scan_marks_disappearing_build_outputs(tmp_path, monkeypatch):
    (tmp_path / "retained").write_bytes(b"abc")

    def walk(root, *, onerror, followlinks):
        assert root == tmp_path and not followlinks
        yield root, [], ["removed.o.tmp", "retained"]
        onerror(FileNotFoundError(2, "removed", str(root / "old-build-dir")))

    monkeypatch.setattr(local.os, "walk", walk)
    size = local.target_size(tmp_path)
    assert size["files"] == 1 and size["bytes"] == 3
    assert size["vanished_entries"] == 2
    assert size["allocated_bytes"] == (tmp_path / "retained").stat().st_blocks * 512


def test_cache_scan_refuses_missing_target_or_unreadable_directory(tmp_path, monkeypatch):
    with pytest.raises(FileNotFoundError):
        local.target_size(tmp_path / "missing")

    def walk(root, *, onerror, followlinks):
        onerror(PermissionError(13, "unreadable", str(root / "denied")))

    monkeypatch.setattr(local.os, "walk", walk)
    with pytest.raises(PermissionError):
        local.target_size(tmp_path)


def test_cache_scan_refuses_replaced_target(tmp_path, monkeypatch):
    target = tmp_path / "target"
    target.mkdir()
    link = tmp_path / "link"
    link.symlink_to(target, target_is_directory=True)
    with pytest.raises(ValueError, match="target"):
        local.target_size(link)

    def walk(root, *, onerror, followlinks):
        root.rename(tmp_path / "old")
        root.mkdir()
        yield root, [], ["vanished.o"]

    monkeypatch.setattr(local.os, "walk", walk)
    with pytest.raises(ValueError, match="target"):
        local.target_size(target)


@pytest.fixture
def measured_run(tmp_path, monkeypatch):
    """Exercise report admission and real source/target checks without compiling."""
    root = (tmp_path / "workspace").resolve()
    root.mkdir()
    (root / "Cargo.toml").write_text('[package]\nname="fixture"\nversion="0.1.0"\n')
    (root / "lib.rs").write_text("//! Unchanged fixture source.\n")
    toolchain = tmp_path / "toolchain"
    toolchain.mkdir()
    compiler, cargo = toolchain / "rustc", toolchain / "cargo"
    compiler.write_bytes(b"pinned rustc bytes")
    cargo.write_bytes(b"pinned cargo bytes")
    state = SimpleNamespace(root=root, target=tmp_path / "target", out=tmp_path / "report.json",
                            compiler=compiler, cargo=cargo, calls=[], on_cargo=lambda: None)
    state.artifact = {
        "reason": "compiler-artifact", "package_id": "fixture@0.1.0",
        "manifest_path": str(root / "Cargo.toml"), "fresh": True, "features": [],
        "target": {"name": "fixture", "src_path": str(root / "lib.rs"),
                   "kind": ["lib"], "crate_types": ["lib"]},
        "profile": {"opt_level": "0", "debuginfo": 0, "debug_assertions": True,
                    "overflow_checks": True, "test": False},
    }
    state.messages = [state.artifact, {"reason": "build-finished", "success": True}]
    state.phases = {"cargo_seconds": 1}
    for key in ("RUSTC", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"):
        monkeypatch.delenv(key, raising=False)
    monkeypatch.setattr(local, "host_load", lambda: {"load_average": [0, 0, 0], "compiler_processes": []})
    monkeypatch.setattr(local.platform, "platform", lambda: "fixture-host")
    monkeypatch.setattr(api, "tracked_and_untracked_paths", lambda *_: ["Cargo.toml", "lib.rs"])
    monkeypatch.setattr(api, "git_index_entries", lambda *_: ())
    monkeypatch.setattr(api, "validate_git_worktree", lambda *_: None)
    monkeypatch.setattr(api, "closed_git_revision", lambda *_: "fixture-revision")

    def check_output(command, **kwargs):
        if command[:2] == ["rustup", "which"]:
            return str(toolchain / command[2]) + "\n"
        assert command in ([str(compiler), "-vV"], [str(cargo), "-vV"])
        return Path(command[0]).name + " fixture-version\n"

    def run(command, **kwargs):
        state.calls.append((command, kwargs["env"].copy()))
        if Path(command[1]).name == "check_cargo_target_owner.py":
            owner.check_lane_role(Path(kwargs["env"]["CARGO_TARGET_DIR"]), root)
        else:
            assert Path(command[0]).name in ("cargo_fast.sh", "cargo")
            state.on_cargo()
            for message in state.messages:
                kwargs["stdout"].write(json.dumps(message) + "\n")
            if Path(command[0]).name == "cargo_fast.sh":
                kwargs["stderr"].write(local.TIMING_PREFIX + json.dumps(state.phases) + "\n")
            else:
                kwargs["stderr"].write("    Blocking waiting for file lock on build directory\n")
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(local.subprocess, "check_output", check_output)
    monkeypatch.setattr(local.subprocess, "run", run)

    def invoke(*options, cargo_args=()):
        result = local.run(["--root", str(root), "--target-dir", str(state.target),
                            "--out", str(state.out), *options, "--", "check", "--lib", *cargo_args], api)
        return result, json.loads(state.out.read_text())

    state.invoke = invoke
    return state


@pytest.mark.parametrize("options", [(), ("--direct",)])
@pytest.mark.parametrize("selector", ["relative", "symlink", "local", "short", "cluster", "duplicate"])
def test_manifest_must_belong_to_the_profiled_checkout(measured_run, options, selector):
    case = measured_run
    foreign = case.root.parent / "Cargo.toml"
    foreign.write_bytes((case.root / "Cargo.toml").read_bytes())
    if selector in ("symlink", "cluster"):
        (case.root / "link").symlink_to(case.root.parent, target_is_directory=True)
    args = {"relative": ["--manifest-path", "../Cargo.toml"],
            "symlink": ["--manifest-path=link/Cargo.toml"],
            "short": ["-m", "../Cargo.toml"],
            "cluster": ["-qrm=link/Cargo.toml"],
            "duplicate": ["-m../Cargo.toml", "--manifest-path=Cargo.toml"],
            "local": ["--manifest-path", "Cargo.toml"]}[selector]
    result, report = case.invoke(*options, cargo_args=args)
    if selector == "local":
        assert result == 0 and report["valid"]
    else:
        assert result == 3 and not report["valid"]
        assert "manifest" in report["error"]
        assert not case.calls and not case.target.exists()


@pytest.mark.parametrize("options", [(), ("--direct",)])
@pytest.mark.parametrize("kind", ["ignored", "ignored-link", "ignored-destination"])
@pytest.mark.parametrize("short", [False, True])
def test_manifest_must_be_in_the_source_snapshot(measured_run, options, kind, short):
    case = measured_run
    tracked = case.root / "Cargo.toml"
    ignored = case.root / "target/detached/Cargo.toml"
    ignored.parent.mkdir(parents=True)
    if kind == "ignored-link":
        ignored.symlink_to(tracked)
    else:
        ignored.write_bytes(tracked.read_bytes())
    if kind == "ignored-destination":
        tracked.unlink()
        tracked.symlink_to(ignored)
    selected = tracked if kind == "ignored-destination" else ignored
    args = ["-vvm" + str(selected)] if short else ["--manifest-path", str(selected)]
    result, report = case.invoke(*options, cargo_args=args)
    assert result == 3 and not report["valid"]
    assert "manifest" in report["error"] and not report["samples"]
    assert all(Path(cmd[1]).name == "check_cargo_target_owner.py" for cmd, _ in case.calls)


@pytest.mark.parametrize("options", [(), ("--direct",)])
def test_inventoried_manifest_symlink_binds_its_destination(measured_run, monkeypatch, options):
    case = measured_run
    manifest = case.root / "Cargo.toml"
    destination = manifest.rename(case.root / "package.toml")
    manifest.symlink_to(destination.name)
    monkeypatch.setattr(api, "tracked_and_untracked_paths",
                        lambda *_: ["Cargo.toml", "lib.rs", "package.toml"])

    def edit_destination():
        destination.write_bytes(destination.read_bytes() + b"# changed\n")

    case.on_cargo = edit_destination
    result, report = case.invoke(*options)
    assert result == 3 and not report["valid"]
    assert len(report["samples"]) == 1
    assert report["source_before"] != report["source_after"]
    assert not report["source_unchanged"]


def test_cache_growth_refuses_a_different_target_after_cargo(measured_run):
    case = measured_run

    def replace_target():
        case.target.rename(case.target.with_name("previous"))
        case.target.mkdir()

    case.on_cargo = replace_target
    result, report = case.invoke()
    assert result == 3 and not report["valid"]
    assert "target directory changed" in report["error"]
    assert "summary" not in report


def test_rejected_release_target_has_no_profiler_state_writes(measured_run):
    case = measured_run
    marker = case.target / ".taira-build-lane/role.json"
    marker.parent.mkdir(parents=True)
    marker.write_text(json.dumps({"schema": "taira.cargo-lane.v1", "role": "release",
                                  "repo_root": str(case.root)}))
    marker.chmod(0o600)
    before = marker.read_bytes()
    result, report = case.invoke()
    assert result == 3 and not report["valid"]
    assert "authenticated release lane" in report["error"]
    assert not (case.target / ".iroha-local-profile").exists()
    assert {path.name for path in case.target.iterdir()} == {".taira-build-lane"}
    assert marker.read_bytes() == before
    assert len(case.calls) == 1


def test_local_log_is_decoded_once_and_keeps_build_scripts_in_order(measured_run, monkeypatch):
    scripts = [{"reason": "build-script-executed", "package_id": name} for name in ("b", "a")]
    lines = [json.dumps(item) for item in [
        scripts[0], measured_run.artifact, {"reason": "compiler-message"}, scripts[1],
        {"reason": "build-finished", "success": True},
    ]]
    decoded = []
    loads = json.loads

    def decode(line):
        decoded.append(line)
        return loads(line)

    monkeypatch.setattr(api.json, "loads", decode)
    messages = api.parse_cargo_messages(lines)
    local.validate_cargo_evidence(messages)
    assert decoded == lines
    assert messages.artifacts == [measured_run.artifact]
    assert messages.build_scripts == scripts


@pytest.mark.parametrize("kind", ["empty", "unknown", "incomplete", "failed", "duplicate-finish",
                                  "mixed", "string-fresh", "missing-fresh"])
def test_invalid_cargo_evidence_cannot_claim_a_fresh_success(measured_run, kind):
    case = measured_run
    if kind == "empty":
        case.messages = [{"reason": "build-finished", "success": True}]
    elif kind == "unknown":
        case.messages[0] = {"reason": "unknown-artifact", "fresh": True}
    elif kind == "incomplete":
        case.messages[0] = {"reason": "compiler-artifact", "fresh": True}
    elif kind == "mixed":
        case.messages.insert(1, {"reason": "compiler-artifact", "fresh": False})
    elif kind == "string-fresh":
        case.messages[0]["fresh"] = "false"
    elif kind == "missing-fresh":
        del case.messages[0]["fresh"]
    elif kind == "failed":
        case.messages[1]["success"] = False
    else:
        case.messages.append({"reason": "build-finished", "success": True})
    result, report = case.invoke()
    assert result == 3 and not report["valid"]
    assert "artifact" in report["error"] or "successful build" in report["error"]
    assert report["samples"][0]["returncode"] == 0
    assert not report.get("summary", {}).get("zero_rebuilt_artifacts", False)


@pytest.mark.parametrize("phases", [{}, {"cargo_seconds": 0.1}])
def test_failed_command_keeps_sample_and_log(measured_run, monkeypatch, phases):
    case = measured_run
    case.messages = []
    case.phases = phases
    run = local.subprocess.run

    def fail_command(command, **kwargs):
        completed = run(command, **kwargs)
        if Path(command[0]).name == "cargo_fast.sh":
            kwargs["stderr"].write("cargo-fast: command failed: source changed\n")
            completed.returncode = 3
        return completed

    monkeypatch.setattr(local.subprocess, "run", fail_command)
    result, report = case.invoke()
    assert result == 3 and not report["valid"]
    assert len(report["samples"]) == 1
    sample = report["samples"][0]
    assert sample["returncode"] == 3 and sample["elapsed_seconds"] >= 0
    assert sample["fresh"] == sample["compiled"] == 0
    assert report["error"] == f"local command exited 3; see {sample['stderr']}"
    assert "source changed" in Path(sample["stderr"]).read_text()
    assert not report.get("summary", {}).get("zero_rebuilt_artifacts", False)
    assert len(case.calls) == 2


@pytest.mark.parametrize("change", ["source", "toolchain"])
def test_source_or_toolchain_drift_invalidates_saved_report(measured_run, change):
    case = measured_run
    if change == "source":
        case.on_cargo = lambda: (case.root / "lib.rs").write_text("//! Changed source.\n")
        error = "local source changed"
    else:
        case.on_cargo = lambda: case.compiler.write_bytes(b"changed compiler")
        error = "toolchain changed"
    result, report = case.invoke()
    assert result == 3 and not report["valid"]
    assert error in report["error"]
    assert report["schema"] == "iroha-local-build-diagnostic-v1"
    assert report["release_qualification"] is False
    assert len(report["samples"]) == 1
    if change == "source":
        assert report["source_unchanged"] is False


@pytest.mark.parametrize("options", [(), ("--direct",)])
def test_command_and_report_use_pinned_toolchain_paths_and_bytes(measured_run, monkeypatch, options):
    case = measured_run
    monkeypatch.setenv("PATH", "/caller/custom/path:/usr/bin:/bin")
    monkeypatch.setenv("VERGEN_GIT_SHA", "inherited")
    monkeypatch.setenv("CARGO_INCREMENTAL", "0")
    monkeypatch.setenv("CARGO_BUILD_JOBS", "1")
    monkeypatch.setenv("CMAKE_BUILD_PARALLEL_LEVEL", "1")
    monkeypatch.setenv("CARGO_CACHE_RUSTC_INFO", "1")
    for profile in ("DEV", "TEST", "RELEASE", "BENCH"):
        for override in ("", "BUILD_OVERRIDE_"):
            monkeypatch.setenv(f"CARGO_PROFILE_{profile}_{override}CODEGEN_UNITS", "1")
    result, report = case.invoke(*options)
    assert result == 0 and report["valid"]
    # The first ownership guard runs before any private executable exists.
    initial = case.calls[0][1]
    assert initial["RUSTC_WRAPPER"] == initial["RUSTC_WORKSPACE_WRAPPER"] == ""
    for environment in [report["command_environment"], *(env for _, env in case.calls[1:])]:
        assert environment["CARGO_BUILD_JOBS"] == environment["CMAKE_BUILD_PARALLEL_LEVEL"] == "1"
        assert environment["CARGO_PROFILE_DEV_CODEGEN_UNITS"] == "1"
        assert environment["CARGO_INCREMENTAL"] == "1"
        assert environment["VERGEN_GIT_SHA"] == "local-fast-build"
        assert environment["CARGO_BUILD_RUSTC_WRAPPER"] == ""
        assert environment["RUSTC"] == str(case.compiler)
        assert environment["PATH"].split(os.pathsep)[0] == str(case.cargo.parent)
        assert environment["CARGO_TARGET_DIR"] == str(case.target)
        assert environment["CARGO_CACHE_RUSTC_INFO"] == "1"
        assert "RUSTC_WORKSPACE_WRAPPER" not in environment
        wrapper = Path(environment["RUSTC_WRAPPER"])
        assert wrapper.parent == case.target / ".iroha-local-profile"
        assert hashlib.sha256(wrapper.read_bytes()).hexdigest() == report["compiler_wrapper_sha256"]
    for name, path in (("cargo", case.cargo), ("rustc", case.compiler)):
        assert report["toolchain"][name]["path"] == str(path)
        assert report["toolchain"][name]["sha256"] == hashlib.sha256(path.read_bytes()).hexdigest()
    assert report["summary"]["zero_rebuilt_artifacts"]
    assert report["samples"][0]["fresh"] == 1


def test_darwin_compiler_library_setup_survives_quoting_and_preserves_existing_path(tmp_path, monkeypatch):
    home = tmp_path / "selected compiler's directory"
    compiler = home / "bin/rustc"
    monkeypatch.setattr(sys, "platform", "darwin")
    assert local.compiler_library_setup(compiler) == ""
    lib = home / "lib"
    lib.mkdir(parents=True)
    (lib / "libLLVM.dylib").touch()
    setup = local.compiler_library_setup(compiler)
    for initial, expected in [("unset DYLD_FALLBACK_LIBRARY_PATH", str(lib)),
                              ("DYLD_FALLBACK_LIBRARY_PATH=original", "original")]:
        script = initial + "\n" + setup + 'printf %s "$DYLD_FALLBACK_LIBRARY_PATH"'
        assert subprocess.check_output(["/bin/sh", "-c", script], text=True) == expected
    monkeypatch.setattr(sys, "platform", "linux")
    assert local.compiler_library_setup(compiler) == ""


def test_pinned_wrapper_only_executes_the_selected_compiler(tmp_path):
    compiler = tmp_path / "test compiler's path"
    compiler.write_text('#!/bin/sh\nprintf "%s\\n" "$@"\nexit 37\n')
    compiler.chmod(0o700)
    refused = tmp_path / "unselected"
    refused.write_text("#!/bin/sh\nexit 99\n")
    refused.chmod(0o700)
    env = {"RUSTC": str(compiler), "RUSTC_WORKSPACE_WRAPPER": str(refused),
           "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER": str(refused)}
    digest = local.pin_cargo_wrapper(tmp_path, env)
    assert set(env) == {"RUSTC", "RUSTC_WRAPPER"}
    wrapper = Path(env["RUSTC_WRAPPER"])
    assert digest == local.pin_cargo_wrapper(tmp_path, env)
    result = subprocess.run([wrapper, compiler, "one two", "--version"], capture_output=True, text=True)
    assert result.returncode == 37 and result.stdout == "one two\n--version\n"
    for args in ([], [refused], [refused, compiler], [refused, refused, compiler]):
        assert subprocess.run([wrapper, *args]).returncode == 125
    wrapper.chmod(0o700)
    wrapper.write_text("#!/bin/sh\nexit 0\n")
    wrapper.chmod(0o500)
    with pytest.raises(ValueError, match="instrument changed"):
        local.pin_cargo_wrapper(tmp_path, env)


@pytest.mark.parametrize("options", [(), ("--direct",)])
def test_wrapper_drift_invalidates_profile(measured_run, options):
    def replace_wrapper():
        wrapper = Path(measured_run.calls[-1][1]["RUSTC_WRAPPER"])
        wrapper.unlink()
        wrapper.write_text("#!/bin/sh\nexit 0\n")
        wrapper.chmod(0o500)

    measured_run.on_cargo = replace_wrapper
    result, report = measured_run.invoke(*options)
    assert result == 3 and not report["valid"]
    assert "compiler wrapper changed" in report["error"]


def test_direct_cargo_keeps_lane_checks_and_times_only_cargo(measured_run):
    case = measured_run
    result, report = case.invoke("--direct", "--warmup", "1", "--repeat", "2")
    assert result == 0 and report["valid"]
    assert len(case.calls) == 7
    for guard, call in zip(case.calls[1::2], case.calls[2::2], strict=True):
        assert Path(guard[0][1]).name == "check_cargo_target_owner.py"
        assert call[0] == [str(case.cargo), "check", "--lib", "--locked", "--offline",
                           "--message-format=json", "--timings"]
        assert call[1]["VERGEN_GIT_SHA"] == "local-fast-build"
        assert call[1]["CARGO_INCREMENTAL"] == "1"
    assert report["profiler_lock_wait_seconds"] >= 0
    assert report["source_check_seconds"].keys() == {"before", "after"}
    assert min(report["source_check_seconds"].values()) >= 0
    for sample in report["warmup"] + report["samples"]:
        assert sample["cargo_seconds"] == sample["elapsed_seconds"]
        assert sample["cargo_lock_notices"] == 1


@pytest.mark.parametrize("options", [(), ("--direct",)])
def test_stable_metadata_refuses_even_an_empty_sealed_marker(measured_run, monkeypatch, options):
    monkeypatch.setenv("IROHA_GIT_COMMIT_HASH", "")
    result, report = measured_run.invoke(*options)
    assert result == 3 and "IROHA_GIT_COMMIT_HASH" in report["error"]
    assert not measured_run.calls and not measured_run.target.exists()


def test_unchanged_bytes_with_a_new_revision_refuse_comparison(measured_run, monkeypatch):
    revisions = iter(["old", "new"])
    monkeypatch.setattr(api, "closed_git_revision", lambda *_: next(revisions))
    result, report = measured_run.invoke()
    assert result == 3 and not report["valid"]
    assert report["source_before"] == report["source_after"]
    assert not report["source_unchanged"]


@pytest.mark.parametrize("key", ["RUSTC", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"])
def test_custom_compiler_overrides_fail_before_target_writes(measured_run, monkeypatch, key):
    case = measured_run
    monkeypatch.setenv(key, "/caller/compiler-or-wrapper")
    result, report = case.invoke()
    assert result == 3 and not report["valid"]
    assert "unset custom compiler/wrapper" in report["error"]
    assert not case.target.exists()
    assert not case.calls


GITLINK_OID = "3f379811fcc86cca2345ec59c56686501b710afe"


@pytest.fixture
def gitlink_repo(tmp_path):
    """A real local index with an optional uninitialized sibling, without Cargo."""
    root = tmp_path / "repo"
    root.mkdir()
    environment = local.git_environment(os.environ)
    git = shutil.which("git")
    if git is None:
        pytest.skip("Git is required")
    subprocess.run([git, "init", "--quiet", str(root)], env=environment, check=True)
    (root / "source.rs").write_text("//! Retained source.\n")
    subprocess.run([git, "-C", str(root), "add", "source.rs"], env=environment, check=True)
    subprocess.run([git, "-C", str(root), "update-index", "--add", "--cacheinfo",
                    f"160000,{GITLINK_OID},iroha-docs"], env=environment, check=True)
    return root, environment, git


def test_local_gitlink_records_bind_oid_and_missing_or_empty_state(gitlink_repo, monkeypatch):
    root, environment, git = gitlink_repo
    records = []
    canonical = api.canonical_json_bytes
    def collect(value):
        assert set(value) == {"bytes", "executable", "kind", "path", "sha256"}
        records.append(value)
        return canonical(value)
    monkeypatch.setattr(api, "canonical_json_bytes", collect)
    missing = local.source_snapshot(root, environment, git, api)
    assert missing.files == 2 and missing.deleted == 0
    assert missing.bytes == (root / "source.rs").stat().st_size
    link_record = next(record for record in records if record["kind"] == "gitlink")
    assert link_record["bytes"] == 0 and link_record["executable"] is False
    assert link_record["path"] == "iroha-docs"
    assert hashlib.sha256(b"".join(canonical(record) + b"\n" for record in records)).hexdigest() == missing.sha256
    (root / "iroha-docs").mkdir()
    empty = local.source_snapshot(root, environment, git, api)
    assert empty != missing
    assert local.source_snapshot(root, environment, git, api) == empty
    subprocess.run([git, "-C", str(root), "update-index", "--cacheinfo",
                    f"160000,{'b' * 40},iroha-docs"], env=environment, check=True)
    assert local.source_snapshot(root, environment, git, api) != empty
    with pytest.raises(ValueError, match="submodules unsupported"):
        api.source_fingerprint(root, ["iroha-docs", "source.rs"])
    with pytest.raises(ValueError, match="submodules unsupported"):
        api.capture_source_snapshot(root, ["iroha-docs"], root.parent / "isolated")


@pytest.mark.parametrize("kind", ["populated", "initialized", "file", "symlink", "dangling"])
def test_local_gitlinks_reject_every_nonempty_or_link_type(gitlink_repo, kind):
    root, environment, git = gitlink_repo
    path = root / "iroha-docs"
    if kind in ("populated", "initialized"):
        path.mkdir()
        (path / (".git" if kind == "initialized" else "source.rs")).write_text("unread source")
    elif kind == "file":
        path.write_text("not a submodule directory")
    else:
        path.symlink_to(root / ("source.rs" if kind == "symlink" else "absent"))
    with pytest.raises(ValueError, match="local gitlink"):
        local.source_snapshot(root, environment, git, api)


@pytest.mark.parametrize("kind", ["file", "symlink"])
def test_gitlink_missing_ancestor_must_not_be_a_file_or_symlink(tmp_path, kind):
    if kind == "file":
        (tmp_path / "parent").write_text("blocked")
    else:
        (tmp_path / "parent").symlink_to(tmp_path / "absent")
    with pytest.raises(ValueError, match="local gitlink"):
        api.source_fingerprint(tmp_path, ["parent/docs"], gitlinks={"parent/docs": GITLINK_OID})


def test_gitlink_missing_ancestor_and_sha256_commit_are_supported(tmp_path):
    missing = api.source_fingerprint(tmp_path, ["parent/docs"], gitlinks={"parent/docs": "a" * 64})
    (tmp_path / "parent").mkdir()
    assert api.source_fingerprint(tmp_path, ["parent/docs"], gitlinks={"parent/docs": "a" * 64}) == missing
    (tmp_path / "parent/docs").mkdir()
    assert api.source_fingerprint(tmp_path, ["parent/docs"], gitlinks={"parent/docs": "a" * 64}) != missing


@pytest.mark.parametrize("change", ["populate", "swap", "appear", "appear-disappear", "ancestor-swap"])
def test_gitlink_witnesses_reject_changes_during_source_reads(tmp_path, monkeypatch, change):
    root = tmp_path / "repo"
    root.mkdir()
    relative = "parent/docs" if change == "ancestor-swap" else "docs"
    link = root / relative
    if change not in ("appear", "appear-disappear"):
        link.mkdir(parents=True)
    (root / "source.rs").write_text("source")
    read = api._read_regular_stable_at
    def mutate(*args):
        if change == "populate":
            (link / ".git").write_text("initialized")
        elif change == "swap":
            link.rename(tmp_path / "old")
            link.mkdir()
        elif change == "ancestor-swap":
            link.parent.rename(tmp_path / "old")
            link.mkdir(parents=True)
        else:
            link.mkdir()
            if change == "appear-disappear":
                link.rmdir()
        return read(*args)
    monkeypatch.setattr(api, "_read_regular_stable_at", mutate)
    with pytest.raises(ValueError, match="gitlink"):
        api.source_fingerprint(root, [relative, "source.rs"], gitlinks={relative: GITLINK_OID})


def test_gitlink_replacement_between_lstat_and_open_is_refused(tmp_path, monkeypatch):
    (tmp_path / "docs").mkdir()
    (tmp_path / "elsewhere").mkdir()
    opened = api._open_child_directory_at
    def swap(parent, name, before=None, **kwargs):
        if name == "docs":
            (tmp_path / "docs").rmdir()
            (tmp_path / "docs").symlink_to(tmp_path / "elsewhere")
        return opened(parent, name, before, **kwargs)
    monkeypatch.setattr(api, "_open_child_directory_at", swap)
    with pytest.raises((ValueError, OSError)):
        api.source_fingerprint(tmp_path, ["docs"], gitlinks={"docs": GITLINK_OID})


@pytest.mark.parametrize("mapping", [{"elsewhere": GITLINK_OID}, {"docs": "0" * 40},
                                      {"docs": "x" * 40}, {"docs": "a" * 39}])
def test_gitlink_mapping_must_be_selected_and_have_a_commit_identity(tmp_path, mapping):
    with pytest.raises(ValueError):
        api.source_fingerprint(tmp_path, ["docs"], gitlinks=mapping)


@pytest.mark.parametrize("raw", [b"160000 bad 0\tdocs\0", b"160000 " + b"a" * 40 + b" 4\tdocs\0",
    b"160000 " + b"a" * 40 + b" 0\t../docs\0", b"160000 " + b"a" * 40 + b" 0\t.\0",
    b"160000 " + b"a" * 40 + b" 0\tdocs", (b"160000 " + b"a" * 40 + b" 0\tdocs\0") * 2])
def test_git_index_parser_rejects_invalid_or_duplicate_records(tmp_path, monkeypatch, raw):
    monkeypatch.setattr(api.subprocess, "check_output", lambda *_args, **_kwargs: raw)
    with pytest.raises(ValueError):
        api.git_index_entries(tmp_path, {}, "/git", tmp_path)


def test_local_gitlink_conflict_is_not_silently_collapsed(gitlink_repo, monkeypatch):
    root, environment, git = gitlink_repo
    monkeypatch.setattr(api, "git_index_entries", lambda *_: (
        ("iroha-docs", "160000", GITLINK_OID, 1),
        ("iroha-docs", "100644", "a" * 40, 2),
    ))
    with pytest.raises(ValueError, match="conflicted local gitlink"):
        local.source_snapshot(root, environment, git, api)


@pytest.mark.parametrize("change", ["index", "membership", "gitlink-swap"])
def test_local_snapshot_rechecks_index_membership_and_gitlink_witness(gitlink_repo, monkeypatch, change):
    root, environment, git = gitlink_repo
    link = root / "iroha-docs"
    link.mkdir()
    calls = 0
    inventory = api.tracked_and_untracked_paths
    def mutate(*args):
        nonlocal calls
        calls += 1
        if calls == 2:
            if change == "index":
                subprocess.run([git, "-C", str(root), "update-index", "--cacheinfo",
                                f"160000,{'b' * 40},iroha-docs"], env=environment, check=True)
            elif change == "membership":
                (root / "new.rs").write_text("new member")
            else:
                link.rename(root.parent / "old-docs")
                link.mkdir()
        return inventory(*args)
    monkeypatch.setattr(api, "tracked_and_untracked_paths", mutate)
    with pytest.raises(ValueError, match="changed"):
        local.source_snapshot(root, environment, git, api)


def test_local_git_discovery_strips_inherited_overrides(gitlink_repo):
    root, environment, git = gitlink_repo
    expected = local.source_snapshot(root, environment, git, api)
    injected = dict(environment, GIT_DIR="/absent/git", GIT_WORK_TREE="/absent/worktree",
                    GIT_INDEX_FILE="/absent/index", GIT_CONFIG_COUNT="1",
                    GIT_CONFIG_KEY_0="core.worktree", GIT_CONFIG_VALUE_0="/absent/override")
    assert local.source_snapshot(root, injected, git, api) == expected
    assert injected["GIT_DIR"] == "/absent/git", "Cargo's original environment was mutated"


def test_local_snapshot_rejects_wrong_worktree(gitlink_repo):
    root, environment, git = gitlink_repo
    other = root.parent / "other"
    other.mkdir()
    subprocess.run([git, "-C", str(root), "config", "core.worktree", str(other)], env=environment, check=True)
    with pytest.raises(ValueError, match="worktree does not match"):
        local.source_snapshot(root, environment, git, api)


@pytest.fixture
def real_local_profile(tmp_path, monkeypatch):
    if not shutil.which("cargo") or not shutil.which("rustup"):
        pytest.skip("real Cargo and Rustup required")
    root = tmp_path / "workspace"
    scripts = root / "scripts"
    scripts.mkdir(parents=True)
    for name in ("cargo_fast.sh", "check_cargo_target_owner.py", "rustc_incremental.sh"):
        shutil.copy2(ROOT / "scripts" / name, scripts / name)
    shutil.copy2(ROOT / "rust-toolchain.toml", root / "rust-toolchain.toml")
    (root / "Cargo.toml").write_text('[package]\nname="local_profile_fixture"\nversion="0.1.0"\nedition="2024"\n[lib]\npath="lib.rs"\n')
    (root / "lib.rs").write_text('//! Local profiling fixture.\npub fn value() -> u8 { 7 }\n')
    for key in ("IROHA_GIT_COMMIT_HASH", "RUSTC", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER",
                "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER"):
        monkeypatch.delenv(key, raising=False)
    monkeypatch.setenv("CARGO_CACHE_RUSTC_INFO", "1")
    subprocess.run(["git", "init", "--quiet", str(root)], check=True)
    subprocess.run(["git", "-C", str(root), "add", "."], check=True)
    monkeypatch.setattr(api, "closed_git_revision", lambda *_: "fixture-uncommitted")
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, check=True)
    out = tmp_path / "reports" / "first.json"
    arguments = ["--local", "--root", str(root), "--target-dir", str(tmp_path / "target"),
                 "--out", str(out), "--measure-compiler", "--warmup", "1", "--repeat", "2", "--", "check", "--lib"]
    return root, out, arguments


@pytest.mark.parametrize("direct", [False, True])
def test_pinned_profile_refuses_prewarmed_workspace_wrapper(real_local_profile, tmp_path, direct):
    root, out, arguments = real_local_profile
    workspace = tmp_path / "workspace-wrapper"
    workspace.write_text('#!/bin/sh\necho called >> "$0.calls"\nexec "$@" --cfg from_wrapper\n')
    workspace.chmod(0o700)
    config = root / ".cargo/config.toml"
    config.parent.mkdir()
    config.write_text(f"[build]\nrustc-workspace-wrapper = {json.dumps(str(workspace))}\n")
    (root / "lib.rs").write_text('#[cfg(not(from_wrapper))] compile_error!("missing wrapper flag");\n')
    # Ordinary Cargo already built this target with a different command line.
    subprocess.run(["cargo", "check", "--lib", "--offline", "--locked", "--target-dir",
                    str(tmp_path / "target")], cwd=root, check=True)
    calls = tmp_path / "workspace-wrapper.calls"
    before = calls.read_bytes()
    assert before
    if direct:
        arguments.insert(1, "--direct")
    assert api.main(arguments) == 3
    report = json.loads(out.read_text())
    assert not report["valid"]
    assert "workspace wrapper" in Path(report["warmup"][0]["stderr"]).read_text()
    assert calls.read_bytes() == before


def test_real_local_profile_reuses_compiler_and_target_and_refuses_report_overwrite(real_local_profile):
    _, out, arguments = real_local_profile
    assert api.main(arguments) == 0
    report = json.loads(out.read_text())
    assert report["valid"] and report["source_unchanged"]
    assert report["summary"]["zero_rebuilt_artifacts"]
    assert report["warmup"][0]["compiled"] == 1
    assert len(report["warmup"][0]["compiler_measurements"]["compiled"]) == 1
    assert report["warmup"][0]["compiler_measurements"]["compiled"][0]["peak_rss_bytes"] > 0
    assert report["warmup"][0]["compiler_measurements"]["probes"]
    assert all(not row["compiler_measurements"]["probes"] for row in report["samples"])
    original = out.read_bytes()
    assert api.main(arguments) == 3
    assert out.read_bytes() == original
    arguments[arguments.index(str(out))] = str(out.with_name("second.json"))
    assert api.main(arguments) == 0
    second = json.loads(out.with_name("second.json").read_text())
    assert second["warmup"][0]["compiled"] == 0
    assert second["instrumentation"] == report["instrumentation"]
    direct = out.with_name("direct.json")
    arguments[arguments.index("--out") + 1] = str(direct)
    arguments.insert(1, "--direct")
    assert api.main(arguments) == 0
    comparison = json.loads(direct.read_text())
    assert comparison["command"][0] == report["toolchain"]["cargo"]["path"]
    assert comparison["instrumentation"] == report["instrumentation"]
    assert comparison["source_before"] == report["source_after"]
    assert comparison["warmup"][0]["compiled"] == 0
    assert comparison["summary"]["zero_rebuilt_artifacts"]
    assert comparison["samples"][0]["units"] == report["samples"][0]["units"]
    assert comparison["compiler_wrapper_sha256"] == report["compiler_wrapper_sha256"]
    assert all(not row["compiler_measurements"]["probes"] for row in comparison["samples"])
