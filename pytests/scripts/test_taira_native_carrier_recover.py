"""Focused recovery custody tests with fake public files; no Cargo, Git or signing."""
from __future__ import annotations

import copy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import struct
import sys
import time
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("carrier_recovery_test", ROOT / "scripts/taira_native_carrier_recover.py")
owner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(owner)
b = owner.build


def public_file(path, raw, mode=0o400):
    path.write_bytes(raw); path.chmod(mode)
    return {"path": str(path), "sha256": b.sha(raw), "size": len(raw)}


@pytest.fixture
def inputs(tmp_path):
    tmp_path.chmod(0o700)
    roots = {n: tmp_path / n for n in ("built", "controller", "warm", "bootstrap", "cargo-home", "build", "launch")}
    for p in roots.values(): p.mkdir(mode=0o700)
    pub = public_file(tmp_path / "public.gpg", b"public-only-fixture")
    source = {"repo_root": str(roots["built"]), "commit": "a" * 40, "tree": "b" * 40, "signer": "D" * 40,
              "cargo_lock_sha256": "e" * 64, "public_key": pub}
    target = roots["warm"]
    parent = target / "taira-release-sources" / hashlib.sha256(os.fsencode(target)).hexdigest()[:24]
    parent.parent.mkdir(mode=0o700); parent.mkdir(mode=0o700)
    frozen = parent / "source"; frozen.mkdir(mode=0o500)
    tools = {n: {"invocation": "/usr/bin/" + n, "path": "/usr/bin/" + n, "sha256": "f" * 64, "size": 1} for n in b.TOOL_NAMES}
    env = {k: "public" for k in b.ENV_NAMES}
    env.update(PATH="/usr/bin:/bin", HOME=str(tmp_path), CARGO_HOME=str(roots["cargo-home"]), CARGO_TARGET_DIR=str(target),
               CARGO="/usr/bin/cargo", RUSTC="/usr/bin/rustc", RUSTDOC="/usr/bin/rustdoc", RUSTUP_TOOLCHAIN="1.93.1",
               CARGO_BUILD_JOBS="6", CARGO_INCREMENTAL="1", CARGO_NET_OFFLINE="true", CARGO_PROFILE_DEV_SPLIT_DEBUGINFO="unpacked",
               CARGO_PROFILE_TEST_SPLIT_DEBUGINFO="unpacked", LC_ALL="C", PYTHONDONTWRITEBYTECODE="1", PYTHONNOUSERSITE="1",
               IROHA_GIT_COMMIT_HASH=source["commit"], VERGEN_GIT_SHA=source["commit"], CARGO_ZIGBUILD_PYTHON_PATH="/usr/bin/false",
               CC_ENABLE_DEBUG_OUTPUT="1", CARGO_ZIGBUILD_ZIG_PATH=str(frozen / "scripts/zig_linux_gnu.py"),
               CARGO_ENCODED_RUSTFLAGS="-Clinker=/usr/bin/compiler\x1f-Clink-arg=-fuse-ld=/usr/bin/linker")
    bp = {"schema": b.PLAN_SCHEMA, "source": source, "target_dir": str(target), "lane_owner_repo_root": str(roots["bootstrap"]),
          "output_dir": str(roots["build"]), "tools": tools, "environment": env,
          "capacity": {"cargo_additional_bytes": 0, "capture_additional_bytes": 0}}
    b.validate_plan(bp)
    proof = {"commit": source["commit"], "tree": source["tree"], "signer": source["signer"],
             "cargo_lock_sha256": source["cargo_lock_sha256"], "checkout_snapshot_sha256": "0" * 64,
             "controller_sha256": {n: "1" * 64 for n in b.LOADED_SOURCE}}
    observed_tools = {n: dict(v, identity=[0] * 9) for n, v in tools.items()}
    frozen_rows = [{"path": "Cargo.lock", "sha256": source["cargo_lock_sha256"]}]
    request = {"schema": b.RESULT_SCHEMA, "profile": "dev", "target": b.TARGET, "checks_run": False,
               "native_release_qualified": False, "application_ready": False, "deployed": False, "jobs": 6,
               "warm_target_reused": True, "repo_root": source["repo_root"], "source_root": str(frozen), "target_dir": str(target),
               "lane_owner_repo_root": bp["lane_owner_repo_root"], "cwd": "/", "plan_sha256": b.sha(b.canonical(bp)),
               "environment": env, "argv": b.build_command(frozen, target, env["CARGO"]),
               "frozen_snapshot_sha256": b.sha(b.canonical(frozen_rows)), "capacity_observation": [], "tools": observed_tools,
               "source_before": proof, "source_public_key": dict(pub, retained_path=str(roots["build"] / "source-signer-public-key.gpg"))}
    original = {"build_plan": b.canonical(bp), "build_signature": b"original detached fixture", "plan_copy": b.canonical(bp),
                "build_request": b.canonical(request), "build_started": b.canonical({"pid": 10, "argv": request["argv"], "cwd": "/", "started_ns": 2}),
                "cargo_exit": b.canonical({"exit_code": 0, "finished_ns": 3}), "build_stderr": b"Finished dev\n",
                "failure": b.canonical(dict(request, stage="postcheck", exit_code=0, error_type="RuntimeError", finished_ns=4)),
                "producer_stdout": b"actual fixture progress\n", "producer_stderr": owner.FAILURE_MESSAGE}
    key_status = b"[GNUPG:] VALIDSIG " + source["signer"].encode() + b" 123 0 0\n"
    for when in ("before", "after"):
        original[when + "_signature_exit"] = b.canonical({"exit_code": 0})
        original[when + "_signature_stderr"] = key_status
    header = bytearray(64); header[:7] = b"\x7fELF\x02\x01\x01"; struct.pack_into("<HHI", header, 16, 3, 183, 1)
    (target / "debug").mkdir(mode=0o700)
    outputs = {}
    emissions = [{"reason": "compiler-artifact", "target": {"name": "iroha", "kind": ["lib"]}, "executable": None,
                  "manifest_path": str(frozen / "crates/iroha/Cargo.toml")}]
    for name, package in b.BINARIES:
        raw = bytes(header) + name.encode()
        public_file(target / "debug" / name, raw, 0o700)
        outputs[name] = {"sha256": b.sha(raw), "size": len(raw)}
        executable = str(target / "debug" / name)
        emissions.append({"reason": "compiler-artifact", "target": {"name": name, "kind": ["bin"]}, "profile": {"test": False},
                          "manifest_path": str(frozen / "crates" / package / "Cargo.toml"), "filenames": [executable], "executable": executable})
    original["build_stdout"] = b"".join((json.dumps(v, separators=(",", ":")) + "\n").encode()
                                      for v in emissions + [{"reason": "build-finished", "success": True}])
    refs = {}
    for name, raw in original.items():
        path = roots["build"] / owner.BUILD_FILES[name] if name in owner.BUILD_FILES else (roots["launch"] / owner.LAUNCH_FILES[name] if name in owner.LAUNCH_FILES else tmp_path / ("original-plan.json" if name == "build_plan" else "original-plan.json.asc"))
        refs[name] = public_file(path, raw)
    argv = [tools["python"]["path"], "-I", "-B", source["repo_root"] + "/scripts/taira_native_carrier_build.py", "build", "--plan", refs["build_plan"]["path"]]
    outer_env = {"PATH": "/usr/bin:/bin", "HOME": env["HOME"], "LC_ALL": "C", "PYTHONNOUSERSITE": "1", "PYTHONDONTWRITEBYTECODE": "1"}
    original.update(producer_request=b.canonical({"argv": argv, "cwd": "/", "environment": outer_env, "output_dir": bp["output_dir"],
                    "owner_signature": refs["build_signature"], "plan": refs["build_plan"], "signed_source": source}),
                    producer_started=b.canonical({"pid": 11, "argv": argv, "cwd": "/", "output_dir": bp["output_dir"], "started_ns": 1}),
                    producer_exit=b.canonical({"pid": 11, "actual_exit": 1, "finished_ns": 5,
                                              "stdout": refs["producer_stdout"], "stderr": refs["producer_stderr"]}))
    for name in ("producer_request", "producer_started", "producer_exit"):
        refs[name] = public_file(roots["launch"] / owner.LAUNCH_FILES[name], original[name])
    lane = target / ".taira-build-lane"; lane.mkdir(mode=0o700)
    lock_paths = {"lane_role": lane / "role.json", "lane_session": lane / "session.lock", "source_session": parent / "session.lock",
                  "attempt_session": roots["build"] / "session.lock"}
    lock_refs = {}
    for name, p in lock_paths.items():
        raw = b.canonical({"schema": "taira.cargo-lane.v1", "repo_root": bp["lane_owner_repo_root"], "role": "release"}) if name == "lane_role" else b""
        row = public_file(p, raw, 0o600); row["identity"] = list(owner.release.file_identity(p.lstat())); lock_refs[name] = row
    controller = dict(source, repo_root=str(roots["controller"]), commit="c" * 40, tree="d" * 40)
    now = time.time_ns() // 1000000
    plan = {"schema": owner.PLAN_SCHEMA, "owner": {"signer": source["signer"], "public_key": pub}, "controller_source": controller,
            "controller_modules": {n: "2" * 64 for n in owner.MODULE_NAMES}, "built_source": source,
            "build_dir": str(roots["build"]), "launch_dir": str(roots["launch"]), "frozen_source_root": str(frozen),
            "frozen_snapshot_sha256": request["frozen_snapshot_sha256"], "original_files": refs, "locks": lock_refs,
            "native_outputs": outputs, "output_dir": str(tmp_path / "recovered"), "process_output_dir": str(tmp_path / "observed"),
            "issued_at_unix_ms": now - 1000, "expires_at_unix_ms": now + 600000, "operation_id": "3" * 32}
    owner.validate_plan(plan)
    signature = tmp_path / "recovery.asc"; public_file(signature, b"recovery detached fixture")
    return SimpleNamespace(plan=plan, bp=bp, raw=original, request=request, tools=observed_tools, proof=proof,
                           frozen_rows=frozen_rows, controller_proof={"commit": controller["commit"], "controller_sha256": plan["controller_modules"]},
                           signature=signature)


def mock_native(monkeypatch, inputs):
    monkeypatch.setattr(owner.sys, "platform", "linux")
    monkeypatch.setattr(owner.platform, "machine", lambda: "aarch64")
    monkeypatch.setattr(b, "verify_tools", lambda _: inputs.tools)
    monkeypatch.setattr(b, "git_runner", lambda *a: lambda *a: b"unused")
    monkeypatch.setattr(b, "verify_source", lambda *a, **kw: (inputs.proof, b"original entries"))
    monkeypatch.setattr(owner, "verify_controller", lambda *a: inputs.controller_proof)
    monkeypatch.setattr(owner, "verify_controller_bytes", lambda *a: None)
    monkeypatch.setattr(owner.release, "frozen_snapshot", lambda *a: inputs.frozen_rows)
    monkeypatch.setattr(owner.release, "capture_source", lambda *a: pytest.fail("recovery must not recreate captured source"))
    monkeypatch.setattr(b.cache, "admit_source_fingerprints", lambda *a: pytest.fail("recovery must not repair fingerprints"))
    monkeypatch.setattr(b, "metadata_packages", lambda *a: pytest.fail("recovery must not invoke Cargo metadata"))
    monkeypatch.setattr(b, "run_build", lambda *a, **kw: pytest.fail("worker must not invoke Cargo or any build"))
    def keyring(plan, output, env):
        directory = output / "source-public-keyring"; directory.mkdir(mode=0o700)
        return dict(env, GNUPGHOME=str(directory))
    monkeypatch.setattr(b, "public_keyring", keyring)
    def probe(argv, env, output, label, **kwargs):
        assert argv[0] == inputs.bp["tools"]["gpg"]["path"] and "--verify" in argv
        assert kwargs["lock_fds"]
        return SimpleNamespace(stdout=b"[GNUPG:] VALIDSIG " + inputs.bp["source"]["signer"].encode() + b" 123 0 0\n")
    monkeypatch.setattr(b, "run_probe", probe)


@pytest.mark.parametrize("mutate", [
    lambda p: p.update(application_ready=True),
    lambda p: p["controller_source"].update(commit=p["built_source"]["commit"]),
    lambda p: p["controller_modules"].pop("taira_native_carrier_recover.py"),
    lambda p: p["locks"]["lane_session"].update(identity=[True] * 9),
    lambda p: p.update(operation_id="short"),
    lambda p: p.update(expires_at_unix_ms=p["issued_at_unix_ms"] + 3600001),
    lambda p: p.update(output_dir=p["build_dir"] + "/overwrite"),
    lambda p: p["original_files"]["failure"].update(path="/outside/failure.json"),
    lambda p: p["owner"].update(public_key=dict(p["owner"]["public_key"], sha256="9" * 64)),
])
def test_closed_plan_rejects_scope_custody_and_authority_changes(inputs, mutate):
    plan = copy.deepcopy(inputs.plan); mutate(plan)
    with pytest.raises(RuntimeError): owner.validate_plan(plan)


def test_duplicate_nonfinite_or_noncanonical_plan_rejected(inputs, tmp_path):
    for raw in (b'{"x":1,"x":2}', b'{"x":NaN}'):
        with pytest.raises(RuntimeError): owner.parse_json(raw)
    p = tmp_path / "recovery.json"; public_file(p, b.canonical(inputs.plan), 0o600)
    assert owner.read_plan(p)[1] == b.canonical(inputs.plan)
    p.write_text(json.dumps(inputs.plan, indent=2))
    with pytest.raises(RuntimeError, match="canonical"): owner.read_plan(p)
    p.write_bytes(b.canonical(inputs.plan)); p.chmod(0o644)
    with pytest.raises(RuntimeError, match="owner-only"): owner.read_plan(p)


def test_freshness_and_output_separation(inputs):
    owner.freshness(inputs.plan)
    expired = dict(inputs.plan, expires_at_unix_ms=1)
    with pytest.raises(RuntimeError, match="fresh"): owner.freshness(expired)
    overlap = dict(inputs.plan, process_output_dir=inputs.bp["target_dir"] + "/new")
    with pytest.raises(RuntimeError, match="overlaps"): owner.separate_outputs(overlap, inputs.bp)


@pytest.mark.parametrize("name,mutate", [
    ("cargo_exit", lambda v: v.update(exit_code=1)),
    ("producer_exit", lambda v: v.update(actual_exit=0)),
    ("failure", lambda v: v.update(stage="cargo")),
    ("producer_started", lambda v: v.update(pid=999)),
    ("build_request", lambda v: v.update(application_ready=True)),
])
def test_original_contract_refuses_relabelled_or_unrelated_failure(inputs, name, mutate):
    raw = copy.deepcopy(inputs.raw); value = owner.parse_json(raw[name]); mutate(value); raw[name] = b.canonical(value)
    with pytest.raises(RuntimeError): owner.original_contract(inputs.plan, inputs.bp, raw)


def test_original_contract_requires_actual_library_collision_and_retained_source_signer(inputs):
    assert owner.original_contract(inputs.plan, inputs.bp, inputs.raw) == inputs.request
    raw = dict(inputs.raw); raw["build_stdout"] = b"\n".join(raw["build_stdout"].splitlines()[1:])
    with pytest.raises(RuntimeError, match="collision"): owner.original_contract(inputs.plan, inputs.bp, raw)
    raw = dict(inputs.raw); raw["after_signature_stderr"] = b"[GNUPG:] VALIDSIG " + b"E" * 40 + b" 123\n"
    with pytest.raises(RuntimeError, match="signer"): owner.original_contract(inputs.plan, inputs.bp, raw)


def test_detached_signature_requires_native_exact_full_signer(inputs, tmp_path, monkeypatch):
    monkeypatch.setattr(b, "run_probe", lambda *a, **kw: SimpleNamespace(stdout=b"[GNUPG:] VALIDSIG " + b"E" * 40 + b" 123\n"))
    with pytest.raises(RuntimeError, match="full signer"):
        owner.verify_detached(inputs.bp, {"GNUPGHOME": "/public"}, tmp_path, inputs.signature, tmp_path / "plan", "verify", (3,))


def test_descriptor_custody_detects_replacement_before_acceptance(inputs):
    import contextlib
    row = inputs.plan["original_files"]["build_stderr"]; p = Path(row["path"])
    with pytest.raises(owner.contract.ReleaseArtifactError):
        with contextlib.ExitStack() as held:
            fd, info = owner.pin_original(held, row)
            assert owner.read_fd(fd, info.size) == inputs.raw["build_stderr"]
            replacement = p.with_name("replacement"); replacement.write_bytes(p.read_bytes()); replacement.chmod(0o400)
            replacement.replace(p)


def test_public_original_signature_worker_preserves_original_path_bytes_and_mode(inputs, monkeypatch):
    mock_native(monkeypatch, inputs)
    row = inputs.plan["original_files"]["build_signature"]
    path = Path(row["path"]); path.chmod(0o644)
    original = path.read_bytes()
    identity = owner.release.file_identity(path.stat())
    result = owner.execute(inputs.plan, b.canonical(inputs.plan), inputs.signature,
                           b.sha(b.canonical(inputs.plan)), inputs.plan["owner"]["signer"])
    assert {k: result["original_files"]["build_signature"][k] for k in row} == row
    assert Path(result["original_files"]["build_signature"]["retained_path"]).read_bytes() == original
    assert path.read_bytes() == original and owner.release.file_identity(path.stat()) == identity
    assert result["original_producer_exit"] == 1 and result["cargo_rerun"] is False


def test_generic_original_reader_still_rejects_public0644_signature(inputs):
    import contextlib
    row = inputs.plan["original_files"]["build_signature"]
    Path(row["path"]).chmod(0o644)
    with contextlib.ExitStack() as held, pytest.raises(RuntimeError, match="custody"):
        owner.pin_original(held, row)


def test_other_original_roles_do_not_receive_public_signature_exception(inputs, monkeypatch):
    mock_native(monkeypatch, inputs)
    Path(inputs.plan["original_files"]["build_stderr"]["path"]).chmod(0o644)
    with pytest.raises(RuntimeError, match="custody"):
        owner.execute(inputs.plan, b.canonical(inputs.plan), inputs.signature,
                      b.sha(b.canonical(inputs.plan)), inputs.plan["owner"]["signer"])
    assert not Path(inputs.plan["output_dir"], "custody.json").exists()


@pytest.mark.parametrize("change", ["anchor_mode", "parent_mode", "parent_symlink", "file_symlink",
                                   "file_owner", "hardlink", "bytes", "size", "outside", "wrong_suffix"])
def test_public_signature_reader_rejects_unprotected_or_changed_inputs(tmp_path, monkeypatch, change):
    anchor = tmp_path / "runtime"; anchor.mkdir(mode=0o700)
    parent = anchor / "preparation"; parent.mkdir(mode=0o700)
    path = parent / "original.json.asc"
    row = public_file(path, b"public detached signature", 0o644)
    if change == "anchor_mode": anchor.chmod(0o755)
    elif change == "parent_mode": parent.chmod(0o750)
    elif change == "parent_symlink":
        parent.rename(anchor / "retained"); parent.symlink_to(anchor / "retained", target_is_directory=True)
    elif change == "file_symlink":
        path.rename(parent / "retained.asc"); path.symlink_to(parent / "retained.asc")
    elif change == "file_owner":
        original_fstat = owner.os.fstat
        def wrong_owner(fd):
            info = original_fstat(fd)
            if owner.stat.S_ISREG(info.st_mode):
                fields = {name: getattr(info, name) for name in ("st_dev", "st_ino", "st_mode", "st_nlink", "st_uid",
                          "st_gid", "st_size", "st_mtime_ns", "st_ctime_ns")}
                return SimpleNamespace(**dict(fields, st_uid=info.st_uid + 1))
            return info
        monkeypatch.setattr(owner.os, "fstat", wrong_owner)
    elif change == "hardlink": os.link(path, parent / "alias.asc")
    elif change == "bytes": row["sha256"] = "0" * 64
    elif change == "size": row["size"] += 1
    elif change == "outside": anchor = tmp_path / "other"; anchor.mkdir(mode=0o700)
    elif change == "wrong_suffix": path.rename(path.with_suffix(".log")); row["path"] = str(path.with_suffix(".log"))
    with pytest.raises((RuntimeError, OSError, owner.contract.ReleaseArtifactError)):
        with owner.public_build_signature_original(row, anchor): pytest.fail("invalid signature must not be yielded")


@pytest.mark.parametrize("change", ["bytes", "file_replace", "file_mode", "parent_mode", "ancestor_mode", "parent_replace", "anchor_replace"])
def test_public_signature_lease_rechecks_bytes_named_file_and_every_held_ancestor(tmp_path, change):
    anchor = tmp_path / "runtime"; anchor.mkdir(mode=0o700)
    parent = anchor / "preparation"; parent.mkdir(mode=0o700)
    path = parent / "original.json.asc"
    row = public_file(path, b"public detached signature", 0o644)
    with pytest.raises((RuntimeError, OSError, owner.contract.ReleaseArtifactError)):
        with owner.public_build_signature_original(row, anchor) as (fd, info):
            assert owner.read_fd(fd, info.size) == path.read_bytes()
            if change == "bytes": path.write_bytes(b"changed detached contents")
            elif change == "file_replace":
                replacement = parent / "replacement.asc"; public_file(replacement, path.read_bytes(), 0o644); replacement.replace(path)
            elif change == "file_mode": path.chmod(0o600)
            elif change == "parent_mode": parent.chmod(0o755); parent.chmod(0o700)
            elif change == "ancestor_mode": anchor.chmod(0o755); anchor.chmod(0o700)
            elif change == "parent_replace":
                parent.rename(anchor / "retained"); parent.mkdir(mode=0o700); public_file(path, b"public detached signature", 0o644)
            elif change == "anchor_replace":
                anchor.rename(tmp_path / "retained"); anchor.mkdir(mode=0o700)


def test_missing_or_changed_existing_lock_fails_without_creating_output(inputs):
    row = inputs.plan["locks"]["lane_session"]; Path(row["path"]).unlink()
    with pytest.raises((OSError, RuntimeError, owner.contract.ReleaseArtifactError)):
        owner.admit_locks(inputs.plan, inputs.bp)
    assert not Path(inputs.plan["output_dir"]).exists()


def test_worker_captures_exact_native_files_and_preserves_original_failure(inputs, monkeypatch):
    mock_native(monkeypatch, inputs)
    raw = b.canonical(inputs.plan)
    result = owner.execute(inputs.plan, raw, inputs.signature, b.sha(raw), inputs.plan["owner"]["signer"])
    assert result["schema"] == owner.CUSTODY_SCHEMA and result["original_cargo_exit"] == 0 and result["original_producer_exit"] == 1
    assert all(result[k] is False for k in owner.FALSE_FLAGS)
    assert result["built_source"] != result["controller_source"]
    assert Path(inputs.plan["build_dir"], "failure.json").read_bytes() == inputs.raw["failure"]
    assert not Path(inputs.plan["build_dir"], "manifest.json").exists()
    for row in result["artifacts"]:
        p = Path(row["path"])
        assert p.stat().st_mode & 0o777 == 0o500 and b.sha(p.read_bytes()) == inputs.plan["native_outputs"][row["name"]]["sha256"]
    with pytest.raises(RuntimeError, match="already exists"):
        owner.execute(inputs.plan, raw, inputs.signature, b.sha(raw), inputs.plan["owner"]["signer"])


@pytest.mark.parametrize("change", ["ELF", "source", "tools", "busy"])
def test_current_changes_or_busy_lane_never_publish_custody(inputs, monkeypatch, change):
    mock_native(monkeypatch, inputs)
    held = None
    if change == "ELF":
        path = Path(inputs.bp["target_dir"], "debug/iroha"); path.write_bytes(b"changed output")
    elif change == "source":
        monkeypatch.setattr(b, "verify_source", lambda *a, **kw: ({"different": True}, b"entries"))
    elif change == "tools":
        monkeypatch.setattr(b, "verify_tools", lambda _: {"changed": True})
    else:
        import fcntl
        held = os.open(inputs.plan["locks"]["lane_session"]["path"], os.O_RDWR); fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
    try:
        with pytest.raises((RuntimeError, owner.contract.ReleaseArtifactError, owner.release.PrepareError)):
            raw = b.canonical(inputs.plan); owner.execute(inputs.plan, raw, inputs.signature, b.sha(raw), inputs.plan["owner"]["signer"])
        assert not Path(inputs.plan["output_dir"], "custody.json").exists()
        assert Path(inputs.plan["build_dir"], "failure.json").read_bytes() == inputs.raw["failure"]
    finally:
        if held is not None: os.close(held)


def test_coordinator_waits_for_real_worker_exit_before_result(inputs, monkeypatch):
    mock_native(monkeypatch, inputs)
    def child(argv, env, output, locks, **kwargs):
        assert argv[0] == inputs.bp["tools"]["python"]["path"] and argv[4] == "worker" and kwargs["label"] == "worker"
        assert "cargo" not in argv and env["PATH"] == "/usr/bin:/bin" and locks
        public_file(output / "worker.stdout", b"actual worker output"); public_file(output / "worker.stderr", b"")
        assert not (output / "recovery-result.json").exists()
        raw = b.canonical(inputs.plan)
        owner.execute(inputs.plan, raw, inputs.signature, b.sha(raw), inputs.plan["owner"]["signer"])
        assert not (output / "worker.exit.json").exists()
        return 0
    monkeypatch.setattr(b, "run_build", child)
    raw = b.canonical(inputs.plan)
    result = owner.coordinate(inputs.plan, raw, inputs.signature, b.sha(raw), inputs.plan["owner"]["signer"])
    assert result["schema"] == owner.RESULT_SCHEMA and result["recovery_process_actual_exit"] == 0
    assert owner.parse_json(Path(result["recovery_process_exit"]["path"]).read_bytes())["actual_exit"] == 0
    assert result["original_producer_exit"] == 1 and result["current_core_compatible"] is False


def test_failed_worker_actual_exit_preserved_without_result(inputs, monkeypatch):
    mock_native(monkeypatch, inputs)
    def failed(argv, env, output, locks, **kwargs):
        public_file(output / "worker.stdout", b"actual partial output"); public_file(output / "worker.stderr", b"actual failure")
        return 17
    monkeypatch.setattr(b, "run_build", failed)
    raw = b.canonical(inputs.plan)
    with pytest.raises(RuntimeError, match="actual exit"):
        owner.coordinate(inputs.plan, raw, inputs.signature, b.sha(raw), inputs.plan["owner"]["signer"])
    output = Path(inputs.plan["process_output_dir"])
    assert owner.parse_json((output / "worker.exit.json").read_bytes())["actual_exit"] == 17
    assert not (output / "recovery-result.json").exists()


def test_controller_bytes_require_signed_execution_root(inputs):
    with pytest.raises(RuntimeError, match="controller checkout"):
        owner.verify_controller_bytes(inputs.plan)


def test_controller_verifies_its_own_signed_module_closure_separately(inputs, monkeypatch, tmp_path):
    controller = Path(inputs.plan["controller_source"]["repo_root"])
    scripts = controller / "scripts"; scripts.mkdir(mode=0o700)
    loaded = dict(b.LOADED_SOURCE)
    loaded["taira_native_carrier_recover.py"] = owner.RECOVERY_SOURCE
    for name, raw in loaded.items(): public_file(scripts / name, raw)
    plan = copy.deepcopy(inputs.plan); plan["controller_modules"] = {n: b.sha(raw) for n, raw in loaded.items()}
    monkeypatch.setattr(owner, "__file__", str(scripts / "taira_native_carrier_recover.py"))
    monkeypatch.setattr(b, "__file__", str(scripts / "taira_native_carrier_build.py"))
    source = plan["controller_source"]
    def git(root, *args):
        commands = {("rev-parse", "--show-toplevel"): os.fsencode(controller), ("branch", "--show-current"): b"optimizations",
                    ("rev-parse", "HEAD"): source["commit"].encode(), ("rev-parse", source["commit"] + "^{tree}"): source["tree"].encode(),
                    ("write-tree",): source["tree"].encode(), ("status", "--porcelain=v1", "--untracked-files=normal"): b"",
                    ("show", "--no-patch", "--format=%GF", source["commit"]): source["signer"].encode()}
        return commands[args]
    rows = [{"path": "Cargo.lock", "sha256": source["cargo_lock_sha256"]}] + [
        {"path": "scripts/" + n, "kind": "regular", "sha256": b.sha(raw)} for n, raw in loaded.items()]
    monkeypatch.setattr(b, "run_probe", lambda *a, **kw: SimpleNamespace(stderr=b"[GNUPG:] VALIDSIG " + source["signer"].encode() + b" 123\n"))
    monkeypatch.setattr(b.release, "commit_entries", lambda *a: b"entries")
    monkeypatch.setattr(b.release, "source_snapshot", lambda *a: rows)
    proof = owner.verify_controller(plan, inputs.bp, git, {}, tmp_path, "controller")
    assert proof["commit"] == source["commit"] != inputs.bp["source"]["commit"]
    assert proof["controller_sha256"] == plan["controller_modules"]
    rows[-1]["sha256"] = "9" * 64
    with pytest.raises(RuntimeError, match="signed objects"):
        owner.verify_controller(plan, inputs.bp, git, {}, tmp_path, "wrong-object")


def test_late_original_mutation_after_copy_never_publishes_custody(inputs, monkeypatch):
    mock_native(monkeypatch, inputs)
    capture = b.capture_artifacts
    def external_change(*args):
        result = capture(*args)
        p = Path(inputs.plan["original_files"]["build_stderr"]["path"])
        p.chmod(0o600); p.write_bytes(b"external mutation after copy"); p.chmod(0o400)
        return result
    monkeypatch.setattr(b, "capture_artifacts", external_change)
    raw = b.canonical(inputs.plan)
    with pytest.raises(owner.contract.ReleaseArtifactError):
        owner.execute(inputs.plan, raw, inputs.signature, b.sha(raw), inputs.plan["owner"]["signer"])
    assert not Path(inputs.plan["output_dir"], "custody.json").exists()


def test_empty_lock_lease_detects_named_inode_replacement(inputs):
    import contextlib
    row = inputs.plan["locks"]["source_session"]; p = Path(row["path"])
    with pytest.raises(RuntimeError, match="changed"):
        with contextlib.ExitStack() as held:
            fd, info = owner.pin_original(held, row)
            assert info.size == 0 and owner.read_fd(fd, 0) == b""
            p.rename(p.with_name("retained-original-lock")); public_file(p, b"", 0o600)


def test_interrupted_worker_observation_fabricates_no_exit_or_result(inputs, monkeypatch):
    mock_native(monkeypatch, inputs)
    def interrupted(*args, **kwargs): raise KeyboardInterrupt
    monkeypatch.setattr(b, "run_build", interrupted)
    raw = b.canonical(inputs.plan)
    with pytest.raises(KeyboardInterrupt):
        owner.coordinate(inputs.plan, raw, inputs.signature, b.sha(raw), inputs.plan["owner"]["signer"])
    output = Path(inputs.plan["process_output_dir"])
    assert not (output / "worker.exit.json").exists() and not (output / "recovery-result.json").exists()


def test_original_source_verification_records_old_signed_modules_without_relabelling_controller(inputs, tmp_path, monkeypatch):
    source = inputs.bp["source"]; root = Path(source["repo_root"])
    def git(selected, *args):
        commands = {("rev-parse", "--show-toplevel"): os.fsencode(root), ("branch", "--show-current"): b"optimizations",
                    ("rev-parse", "HEAD"): source["commit"].encode(), ("rev-parse", source["commit"] + "^{tree}"): source["tree"].encode(),
                    ("write-tree",): source["tree"].encode(), ("status", "--porcelain=v1", "--untracked-files=normal"): b"",
                    ("show", "--no-patch", "--format=%GF", source["commit"]): source["signer"].encode()}
        return commands[args]
    rows = [{"path": "Cargo.lock", "sha256": source["cargo_lock_sha256"]}] + [
        {"path": "scripts/" + n, "kind": "regular", "sha256": "9" * 64} for n in b.LOADED_SOURCE]
    monkeypatch.setattr(b, "run_probe", lambda *a, **kw: SimpleNamespace(stderr=b"[GNUPG:] VALIDSIG " + source["signer"].encode() + b" 123\n"))
    monkeypatch.setattr(b.release, "commit_entries", lambda *a: b"entries")
    monkeypatch.setattr(b.release, "source_snapshot", lambda *a: rows)
    proof, _ = b.verify_source(inputs.bp, git, {}, tmp_path, "built", executed_controller=False)
    assert proof["controller_sha256"] == {n: "9" * 64 for n in b.LOADED_SOURCE}
    assert proof["controller_sha256"] != {n: b.sha(raw) for n, raw in b.LOADED_SOURCE.items()}
    with pytest.raises(RuntimeError, match="execute from"):
        b.verify_source(inputs.bp, git, {}, tmp_path, "build-default")
