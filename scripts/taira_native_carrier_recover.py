#!/usr/bin/env python3
"""Recover custody after the native carrier library/bin selector failure.

This separate, owner-signed operation never runs Cargo, repairs fingerprints or
recreates a source capture. It preserves Cargo's original exit 0 and the old
producer's exit 1. A newly signed controller rechecks the exact original source,
tools, logs and native outputs under the existing lane locks, then copies them
to a fresh directory. The coordinator records the worker's actual natural exit
before publishing the distinct recovery result. All readiness claims stay false.
"""
from __future__ import annotations

import argparse
import contextlib
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import stat
import sys
import time

HERE = Path(__file__).resolve().parent
RECOVERY_SOURCE = Path(__file__).read_bytes()
spec = importlib.util.spec_from_file_location("taira_native_carrier_build", HERE / "taira_native_carrier_build.py")
build = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = build
BUILD_SOURCE = (HERE / "taira_native_carrier_build.py").read_bytes()
exec(compile(BUILD_SOURCE, str(HERE / "taira_native_carrier_build.py"), "exec"), build.__dict__)
build.need(build.LOADED_SOURCE["taira_native_carrier_build.py"] == BUILD_SOURCE,
           "carrier controller source changed during source-only import")
contract, release, artifact = build.contract, build.release, build.artifact
PLAN_SCHEMA = "taira.native-carrier-postcheck-recovery.plan.v1"
CUSTODY_SCHEMA = "taira.native-carrier-postcheck-recovery.custody.v1"
RESULT_SCHEMA = "taira.native-carrier-postcheck-recovery.result.v1"
MODULE_NAMES = set(build.LOADED_SOURCE) | {Path(__file__).name}
MAX_LOG = 64 * 1024**2
MAX_RECORD = 1024**2
FAILURE_MESSAGE = b"[taira-native-carrier] failed: Cargo carrier emission differs from selected signed source\n"
BUILD_FILES = {"plan_copy": "plan.json", "build_request": "request.json", "build_started": "started.json",
               "cargo_exit": "cargo-exit.json", "build_stdout": "build.stdout", "build_stderr": "build.stderr",
               "failure": "failure.json", "before_signature_exit": "before-signature.exit.json",
               "after_signature_exit": "after-signature.exit.json", "before_signature_stderr": "before-signature.stderr",
               "after_signature_stderr": "after-signature.stderr"}
LAUNCH_FILES = {"producer_request": "producer.request.actual.json", "producer_started": "producer.started.actual.json",
                "producer_exit": "producer.exit.actual.json", "producer_stdout": "producer.stdout",
                "producer_stderr": "producer.stderr"}
ORIGINAL_NAMES = set(BUILD_FILES) | set(LAUNCH_FILES) | {"build_plan", "build_signature"}
LOCK_NAMES = {"lane_role", "lane_session", "source_session", "attempt_session"}
FALSE_FLAGS = {"checks_run": False, "native_release_qualified": False, "application_ready": False,
               "deployed": False, "current_core_compatible": False, "cargo_rerun": False}


def parse_json(raw):
    """Reject duplicate fields and nonfinite values in public metadata."""
    def pairs(rows):
        result = {}
        for key, value in rows:
            build.need(key not in result, "duplicate metadata field")
            result[key] = value
        return result
    return json.loads(raw, object_pairs_hook=pairs,
                      parse_constant=lambda _: build.need(False, "nonfinite metadata value"))


def reference(row, *, limit=MAX_RECORD, empty=False):
    """Validate a hash-bound public original without selecting ambient paths."""
    build.exact(row, {"path", "sha256", "size"}, "reference")
    build.absolute(row["path"]); build.fingerprint(row["sha256"])
    build.need(type(row["size"]) is int and (0 if empty else 1) <= row["size"] <= limit,
               "public original exceeds bound")


def validate_plan(plan):
    """Validate the closed recovery contract; qualification cannot be supplied."""
    build.exact(plan, {"schema", "owner", "controller_source", "controller_modules", "built_source",
                       "build_dir", "launch_dir", "frozen_source_root", "frozen_snapshot_sha256",
                       "original_files", "locks", "native_outputs", "output_dir", "process_output_dir",
                       "issued_at_unix_ms", "expires_at_unix_ms", "operation_id"}, "recovery plan")
    build.need(plan["schema"] == PLAN_SCHEMA, "unsupported recovery plan")
    build.exact(plan["owner"], {"signer", "public_key"}, "owner")
    signer = plan["owner"]["signer"]
    build.need(isinstance(signer, str) and build.re.fullmatch(r"(?:[0-9A-F]{40}|[0-9A-F]{64})", signer),
               "owner requires a full signing-key fingerprint")
    reference(plan["owner"]["public_key"], limit=build.MAX_PLAN)
    for source in (plan["controller_source"], plan["built_source"]):
        build.exact(source, {"repo_root", "commit", "tree", "signer", "cargo_lock_sha256", "public_key"}, "signed source")
        build.absolute(source["repo_root"])
        build.fingerprint(source["commit"], 40); build.fingerprint(source["tree"], 40)
        build.fingerprint(source["cargo_lock_sha256"])
        reference(source["public_key"], limit=build.MAX_PLAN)
        build.need(source["signer"] == signer and all(source["public_key"][k] == plan["owner"]["public_key"][k]
                   for k in ("sha256", "size")), "source/owner signer or public export differs")
    build.need(plan["controller_source"]["repo_root"] != plan["built_source"]["repo_root"]
               and plan["controller_source"]["commit"] != plan["built_source"]["commit"],
               "recovery controller and original built source must be distinct")
    build.exact(plan["controller_modules"], MODULE_NAMES, "controller modules")
    for digest in plan["controller_modules"].values(): build.fingerprint(digest)
    build.fingerprint(plan["frozen_snapshot_sha256"])
    build.fingerprint(plan["operation_id"], 32)
    for key in ("issued_at_unix_ms", "expires_at_unix_ms"):
        build.need(type(plan[key]) is int and plan[key] > 0, "invalid recovery validity interval")
    build.need(0 < plan["expires_at_unix_ms"] - plan["issued_at_unix_ms"] <= 3600000,
               "recovery validity interval exceeds one hour")
    roots = [build.absolute(plan[k]) for k in ("build_dir", "launch_dir", "frozen_source_root", "output_dir", "process_output_dir")]
    protected = roots[:3] + [build.absolute(plan[k]["repo_root"]) for k in ("controller_source", "built_source")]
    for output in roots[3:]:
        build.need(all(not output.is_relative_to(p) and not p.is_relative_to(output) for p in protected),
                   "recovery output overlaps preserved source or attempt")
    build.need(not roots[3].is_relative_to(roots[4]) and not roots[4].is_relative_to(roots[3]),
               "worker/process outputs must be separate")
    build.exact(plan["original_files"], ORIGINAL_NAMES, "original files")
    for name, row in plan["original_files"].items():
        reference(row, limit=MAX_LOG if name.endswith(("stdout", "stderr")) else MAX_RECORD, empty=name.endswith(("stdout", "stderr")))
        if name in BUILD_FILES: build.need(row["path"] == str(roots[0] / BUILD_FILES[name]), "build original path differs")
        if name in LAUNCH_FILES: build.need(row["path"] == str(roots[1] / LAUNCH_FILES[name]), "launch original path differs")
    build.need(plan["original_files"]["build_plan"]["path"].endswith(".json")
               and plan["original_files"]["build_signature"]["path"].endswith(".asc"), "invalid public authorization paths")
    build.exact(plan["locks"], LOCK_NAMES, "existing locks")
    for row in plan["locks"].values():
        build.exact(row, {"path", "sha256", "size", "identity"}, "existing lock")
        reference({k: row[k] for k in ("path", "sha256", "size")}, empty=True)
        build.need(isinstance(row["identity"], list) and len(row["identity"]) == 9
                   and all(type(v) is int and v >= 0 for v in row["identity"]), "invalid existing lock identity")
    build.exact(plan["native_outputs"], {n for n, _ in build.BINARIES}, "native outputs")
    for row in plan["native_outputs"].values():
        build.exact(row, {"sha256", "size"}, "native output")
        build.fingerprint(row["sha256"])
        build.need(type(row["size"]) is int and 64 <= row["size"] <= build.MAX_BINARY, "invalid native output size")
    return plan


def read_plan(path):
    """Read exact canonical owner-only plan bytes without executable fallbacks."""
    path = release.real_path(build.absolute(str(path)))
    info, raw = contract.stable_read_path(path, max_size=build.MAX_PLAN)
    build.need(path.stat().st_uid == os.geteuid() and info.mode in (0o400, 0o600), "plan must remain owner-only")
    plan = validate_plan(parse_json(raw))
    build.need(raw == build.canonical(plan), "recovery plan must use exact canonical bytes")
    return plan, raw, info


def freshness(plan):
    """Check the signed operation's admission and publication deadline."""
    now = time.time_ns() // 1000000
    build.need(plan["issued_at_unix_ms"] <= now <= plan["expires_at_unix_ms"], "recovery authorization is not fresh")


@contextlib.contextmanager
def empty_original(path):
    """Lease a genuine empty lock/stream without relaxing artifact-file rules."""
    fd = parent = reopened = reopened_parent = -1
    try:
        fd, named, parent = contract._open_anchored_regular(path.parent, path.name)
        before = os.fstat(fd)
        identity = release.file_identity(before)
        build.need(identity == release.file_identity(named) and stat.S_ISREG(before.st_mode)
                   and before.st_size == 0 and before.st_nlink == 1 and before.st_uid == os.geteuid()
                   and stat.S_IMODE(before.st_mode) in (0o400, 0o600), "empty original custody differs")
        info = contract.StableFile(sha256=build.sha(b""), size=0, mode=stat.S_IMODE(before.st_mode), device=before.st_dev,
                                   inode=before.st_ino, mtime_ns=before.st_mtime_ns, ctime_ns=before.st_ctime_ns, link_count=1)
        yield fd, info
        build.need(os.pread(fd, 1, 0) == b"" and release.file_identity(os.fstat(fd)) == identity
                   and release.file_identity(os.stat(path.name, dir_fd=parent, follow_symlinks=False)) == identity,
                   "empty original changed during observation")
        reopened, current, reopened_parent = contract._open_anchored_regular(path.parent, path.name)
        build.need(release.file_identity(os.fstat(reopened)) == identity == release.file_identity(current),
                   "empty original path changed during observation")
    finally:
        for value in (reopened, reopened_parent, fd, parent):
            if value >= 0: os.close(value)


def pin_original(stack, row, *, limit=MAX_RECORD):
    """Hold an authenticated original descriptor until final revalidation."""
    path = release.real_path(build.absolute(row["path"]))
    if row["size"] == 0:
        build.need(row["sha256"] == build.sha(b""), "empty original digest differs")
        return stack.enter_context(empty_original(path))
    info = contract.stable_hash_path(path, max_size=limit)
    build.need(path.stat().st_uid == os.geteuid() and info.mode in (0o400, 0o600)
               and info.sha256 == row["sha256"] and info.size == row["size"], "public original custody/bytes differ")
    fd = stack.enter_context(contract.stable_open_relative(path.parent, path.name, expected=info))
    return fd, info


@contextlib.contextmanager
def public_build_signature_original(row, anchor, *, limit=MAX_RECORD):
    """Lease only an original public 0644 signature behind held 0700 ancestors."""
    path = release.real_path(build.absolute(row["path"]))
    anchor = release.real_path(build.absolute(str(anchor)))
    build.need(path.is_relative_to(anchor) and path != anchor and path.suffix == ".asc",
               "public build signature must stay below its original private runtime")
    directories, fd, reopened = [], -1, -1
    try:
        root, _, root_info = contract._open_absolute_directory(anchor, "public build signature runtime")
        directories.append((root, None, None, release.file_identity(root_info)))
        build.need(root_info.st_uid == os.geteuid() and stat.S_IMODE(root_info.st_mode) == 0o700,
                   "public build signature ancestor must remain owner-held 0700")
        parent = root
        for component in path.relative_to(anchor).parts[:-1]:
            named = os.stat(component, dir_fd=parent, follow_symlinks=False)
            child = os.open(component, contract._directory_open_flags(), dir_fd=parent)
            opened = os.fstat(child)
            directories.append((child, parent, component, release.file_identity(opened)))
            build.need(release.file_identity(named) == release.file_identity(opened)
                       and stat.S_ISDIR(opened.st_mode) and opened.st_uid == os.geteuid()
                       and stat.S_IMODE(opened.st_mode) == 0o700,
                       "public build signature ancestor must remain owner-held 0700")
            parent = child
        named = os.stat(path.name, dir_fd=parent, follow_symlinks=False)
        fd = os.open(path.name, os.O_RDONLY | getattr(os, "O_CLOEXEC", 0)
                     | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0), dir_fd=parent)
        before = os.fstat(fd)
        identity = release.file_identity(before)
        build.need(identity == release.file_identity(named) and stat.S_ISREG(before.st_mode)
                   and before.st_uid == os.geteuid() and before.st_nlink == 1
                   and stat.S_IMODE(before.st_mode) == 0o644 and 0 < before.st_size == row["size"] <= limit,
                   "public build signature custody/size differs")
        build.need(build.sha(read_fd(fd, before.st_size)) == row["sha256"], "public build signature bytes differ")
        info = contract.StableFile(sha256=row["sha256"], size=before.st_size, mode=0o644, device=before.st_dev,
                                   inode=before.st_ino, mtime_ns=before.st_mtime_ns, ctime_ns=before.st_ctime_ns, link_count=1)
        yield fd, info
        build.need(build.sha(read_fd(fd, info.size)) == info.sha256
                   and identity == release.file_identity(os.fstat(fd))
                   == release.file_identity(os.stat(path.name, dir_fd=parent, follow_symlinks=False)),
                   "public build signature changed during observation")
        reopened, _, current = contract._open_absolute_directory(anchor, "public build signature runtime")
        build.need(release.file_identity(current) == directories[0][3], "public build signature runtime path changed")
        for held, held_parent, component, original in directories:
            build.need(release.file_identity(os.fstat(held)) == original,
                       "public build signature ancestor changed during observation")
            if held_parent is not None:
                build.need(release.file_identity(os.stat(component, dir_fd=held_parent, follow_symlinks=False)) == original,
                           "public build signature ancestor path changed")
    finally:
        for value in (fd, reopened):
            if value >= 0: os.close(value)
        for held, _, _, _ in reversed(directories): os.close(held)


def read_fd(fd, size):
    """Read public bytes through their held descriptor, excluding growth."""
    raw = os.pread(fd, size + 1, 0)
    build.need(len(raw) == size, "held original changed")
    return raw


def retain_originals(stack, plan, output):
    """Create exact fresh copies of the required public original records."""
    directory = contract.create_fresh_directory(output / "originals", mode=0o700)
    raw, inventory = {}, {}
    for name, row in plan["original_files"].items():
        limit = MAX_LOG if name.endswith(("stdout", "stderr")) else MAX_RECORD
        if name == "build_signature" and stat.S_IMODE(Path(row["path"]).lstat().st_mode) == 0o644:
            anchor = Path(plan["build_dir"]).parent
            build.need(anchor == Path(plan["built_source"]["repo_root"]).parent,
                       "public build signature requires the original shared private runtime")
            fd, info = stack.enter_context(public_build_signature_original(row, anchor, limit=limit))
        else:
            fd, info = pin_original(stack, row, limit=limit)
        raw[name] = read_fd(fd, info.size)
        dest = directory / name
        contract.exclusive_write_bytes(dest, raw[name], mode=0o600); release.freeze(dest)
        inventory[name] = dict(row, retained_path=str(dest))
    release.freeze(directory, directory=True)
    return raw, inventory


def verify_detached(plan, env, output, signature, signed, label, locks):
    """Require native GPG's exact full signer for the retained original bytes."""
    argv = [plan["tools"]["gpg"]["path"], "--batch", "--no-options", "--homedir", env["GNUPGHOME"],
            "--no-auto-key-retrieve", "--auto-key-locate", "clear", "--status-fd", "1", "--verify", str(signature), str(signed)]
    result = build.run_probe(argv, env, output, label, lock_fds=locks)
    signers = [v.split()[2].decode() for v in result.stdout.splitlines() if v.startswith(b"[GNUPG:] VALIDSIG ")]
    build.need(signers == [plan["source"]["signer"]], "detached owner signature differs from full signer")


def verify_controller_bytes(plan):
    """Bind the interpreter's actual loaded source closure to the signed plan."""
    root = build.absolute(plan["controller_source"]["repo_root"])
    build.need(Path(__file__).resolve() == root / "scripts" / Path(__file__).name, "recovery must execute from its controller checkout")
    loaded = dict(build.LOADED_SOURCE, **{Path(__file__).name: RECOVERY_SOURCE})
    for name, raw in loaded.items():
        build.need(build.sha(raw) == plan["controller_modules"][name] and (root / "scripts" / name).read_bytes() == raw,
                   "executed recovery source differs from signed plan")


def verify_controller(plan, bp, git, env, output, label):
    """Verify new controller commit/modules separately from original build source."""
    verify_controller_bytes(plan)
    cp = dict(bp, source=plan["controller_source"])
    proof, entries = build.verify_source(cp, git, env, output, label)
    rows = {v["path"]: v for v in release.source_snapshot(build.absolute(cp["source"]["repo_root"]), entries)}
    row = rows.get("scripts/" + Path(__file__).name)
    build.need(row is not None and row.get("kind") == "regular" and row["sha256"] == build.sha(RECOVERY_SOURCE),
               "recovery controller differs from signed objects")
    proof["controller_sha256"][Path(__file__).name] = row["sha256"]
    build.need(proof["controller_sha256"] == plan["controller_modules"], "signed controller module closure differs")
    return proof


def original_contract(plan, bp, raw):
    """Prove the bounded original Cargo0/producer1 selector failure and provenance."""
    build.need(raw["build_plan"] == raw["plan_copy"] == build.canonical(bp), "original signed build plan/copy differs")
    build.need(bp["source"] == plan["built_source"] and bp["output_dir"] == plan["build_dir"], "original built source/attempt differs")
    request = parse_json(raw["build_request"])
    expected = {"schema": build.RESULT_SCHEMA, "profile": "dev", "target": build.TARGET, "checks_run": False,
                "native_release_qualified": False, "application_ready": False, "deployed": False, "jobs": 6,
                "warm_target_reused": True, "repo_root": bp["source"]["repo_root"], "source_root": plan["frozen_source_root"],
                "target_dir": bp["target_dir"], "lane_owner_repo_root": bp["lane_owner_repo_root"], "cwd": "/",
                "plan_sha256": build.sha(raw["build_plan"]), "environment": bp["environment"],
                "argv": build.build_command(Path(plan["frozen_source_root"]), Path(bp["target_dir"]), bp["tools"]["cargo"]["path"]),
                "frozen_snapshot_sha256": plan["frozen_snapshot_sha256"]}
    build.need(all(request.get(k) == v and type(request.get(k)) is type(v) for k, v in expected.items()), "original build request differs")
    build.exact(request, set(expected) | {"capacity_observation", "tools", "source_before", "source_public_key"}, "original request")
    build.need(request["source_public_key"] == dict(bp["source"]["public_key"],
               retained_path=str(Path(plan["build_dir"]) / "source-signer-public-key.gpg")), "original source public key differs")
    failure = parse_json(raw["failure"])
    build.exact(failure, set(request) | {"stage", "exit_code", "error_type", "finished_ns"}, "original failure")
    build.need(all(failure[k] == v for k, v in request.items()) and failure["stage"] == "postcheck"
               and type(failure["exit_code"]) is int and failure["exit_code"] == 0 and failure["error_type"] == "RuntimeError"
               and raw["producer_stderr"] == FAILURE_MESSAGE, "original failure is not the bounded selector failure")
    ce, pe = parse_json(raw["cargo_exit"]), parse_json(raw["producer_exit"])
    build.exact(ce, {"exit_code", "finished_ns"}, "Cargo exit")
    build.exact(pe, {"actual_exit", "finished_ns", "pid", "stdout", "stderr"}, "producer exit")
    build.need(type(ce["exit_code"]) is int and ce["exit_code"] == 0 and type(pe["actual_exit"]) is int and pe["actual_exit"] == 1,
               "original actual exits must remain Cargo0/producer1")
    start, ps, pr = (parse_json(raw[k]) for k in ("build_started", "producer_started", "producer_request"))
    build.need(start.get("argv") == request["argv"] and start.get("cwd") == "/" and type(start.get("pid")) is int,
               "original Cargo process differs")
    producer_argv = [bp["tools"]["python"]["path"], "-I", "-B", bp["source"]["repo_root"] + "/scripts/taira_native_carrier_build.py",
                     "build", "--plan", plan["original_files"]["build_plan"]["path"]]
    outer_env = {"PATH": "/usr/bin:/bin", "HOME": bp["environment"]["HOME"], "LC_ALL": "C",
                 "PYTHONNOUSERSITE": "1", "PYTHONDONTWRITEBYTECODE": "1"}
    build.need(pr == {"argv": producer_argv, "cwd": "/", "environment": outer_env, "output_dir": bp["output_dir"],
                      "owner_signature": plan["original_files"]["build_signature"], "plan": plan["original_files"]["build_plan"],
                      "signed_source": bp["source"]}, "original producer request differs")
    build.need(ps.get("argv") == producer_argv and ps.get("cwd") == "/" and ps.get("output_dir") == bp["output_dir"]
               and ps.get("pid") == pe["pid"] and type(pe["pid"]) is int, "original producer process differs")
    build.need(all(type(v) is int for v in (start.get("started_ns"), ps.get("started_ns"), ce.get("finished_ns"),
                                          failure.get("finished_ns"), pe.get("finished_ns")))
               and ps["started_ns"] < start["started_ns"] < ce["finished_ns"] <= failure["finished_ns"] <= pe["finished_ns"],
               "original process chronology differs")
    for stream in ("stdout", "stderr"):
        build.need(pe[stream] == plan["original_files"]["producer_" + stream], "original producer stream differs")
    for when in ("before", "after"):
        build.need(parse_json(raw[when + "_signature_exit"]) == {"exit_code": 0}, "original source signature probe failed")
        signers = [v.split()[2].decode() for v in raw[when + "_signature_stderr"].splitlines() if v.startswith(b"[GNUPG:] VALIDSIG ")]
        build.need(signers == [bp["source"]["signer"]], "original source signature signer differs")
    # Require the actual colliding library emission, not an arbitrary failed
    # producer with otherwise successful bin records.
    values = [parse_json(v) for v in raw["build_stdout"].splitlines() if v.startswith(b"{")]
    collision = [v for v in values if v.get("reason") == "compiler-artifact" and v.get("target", {}).get("name") == "iroha"
                 and v["target"].get("kind") == ["lib"] and v.get("executable") is None
                 and v.get("manifest_path") == plan["frozen_source_root"] + "/crates/iroha/Cargo.toml"]
    build.need(len(collision) == 1, "original Cargo log lacks the selector collision")
    return request


def admit_locks(plan, bp):
    """Require existing lock paths/role before maintained helpers can create anything."""
    target = Path(bp["target_dir"])
    key = hashlib.sha256(os.fsencode(target)).hexdigest()[:24]
    parent = target / "taira-release-sources" / key
    paths = {"lane_role": target / ".taira-build-lane/role.json", "lane_session": target / ".taira-build-lane/session.lock",
             "source_session": parent / "session.lock", "attempt_session": Path(plan["build_dir"]) / "session.lock"}
    build.need(plan["frozen_source_root"] == str(parent / "source"), "original fixed source path differs")
    for name, path in paths.items():
        build.need(plan["locks"][name]["path"] == str(path), "existing lock path differs")
        build.private_directory(path.parent)
        with contextlib.ExitStack() as held:
            fd, info = pin_original(held, plan["locks"][name])
            build.need(info.mode == 0o600 and list(release.file_identity(os.fstat(fd))) == plan["locks"][name]["identity"],
                       "existing lock custody/bytes differ")
    _, raw = contract.stable_read_path(paths["lane_role"], max_size=MAX_RECORD)
    build.need(raw == build.canonical({"schema": "taira.cargo-lane.v1", "repo_root": bp["lane_owner_repo_root"], "role": "release"}),
               "existing warm lane owner differs")


def separate_outputs(plan, bp):
    """Keep both fresh outputs outside all original source and Cargo cache roots."""
    protected = [Path(bp[k]) for k in ("target_dir", "lane_owner_repo_root")] + [Path(bp["source"]["repo_root"]),
                 Path(plan["controller_source"]["repo_root"]), Path(bp["environment"]["CARGO_HOME"])]
    for key in ("output_dir", "process_output_dir"):
        output = Path(plan[key])
        build.need(all(not output.is_relative_to(root) and not root.is_relative_to(output) for root in protected),
                   "recovery output overlaps original lane or Cargo cache")


def execute(plan, raw_plan, signature, expected_sha, expected_signer):
    """Run signed current postchecks/capture while preserving the failed attempt."""
    build.need(sys.platform == "linux" and platform.machine() in ("aarch64", "arm64"), "native Linux ARM host is required")
    build.need(build.sha(raw_plan) == expected_sha and plan["owner"]["signer"] == expected_signer, "externally approved recovery identity differs")
    freshness(plan)
    output = Path(plan["output_dir"])
    build.need(not os.path.lexists(output), "recovery output already exists; preserve it")
    build.private_directory(output.parent)
    _, bp_raw = contract.stable_read_path(Path(plan["original_files"]["build_plan"]["path"]), max_size=build.MAX_PLAN)
    bp = build.validate_plan(parse_json(bp_raw))
    build.need(build.sha(bp_raw) == plan["original_files"]["build_plan"]["sha256"] and bp["source"] == plan["built_source"],
               "original owner plan differs")
    separate_outputs(plan, bp)
    for root in (Path(bp["target_dir"]), Path(bp["lane_owner_repo_root"]), Path(bp["source"]["repo_root"]), Path(plan["controller_source"]["repo_root"])):
        build.private_directory(root)
        build.need(not output.is_relative_to(root) and not root.is_relative_to(output), "recovery output overlaps original lane")
    admit_locks(plan, bp)
    with release.cargo_lane(Path(bp["lane_owner_repo_root"]), Path(bp["target_dir"]), "release") as lane:
        with release.source_lane(Path(bp["source"]["repo_root"]), Path(bp["target_dir"])) as (source, source_lock):
            with release.preparation_lock(Path(plan["build_dir"]), purpose="original failed carrier attempt") as original_lock:
                build.need(not os.path.lexists(Path(plan["build_dir"]) / "manifest.json")
                           and not os.path.lexists(Path(plan["build_dir"]) / "bin"), "failed attempt has accepted/partial artifact capture")
                output = contract.create_fresh_directory(output, mode=0o700)
                with release.preparation_lock(output, purpose="native carrier postcheck recovery") as operation_lock:
                    locks = (lane, source_lock, original_lock, operation_lock)
                    base = {"schema": CUSTODY_SCHEMA, "profile": "dev", **FALSE_FLAGS, "plan_sha256": expected_sha,
                            "operation_id": plan["operation_id"], "process_output_dir": plan["process_output_dir"],
                            "built_source": plan["built_source"], "controller_source": plan["controller_source"]}
                    stage = "authorization"
                    try:
                        release.write_record(output / "worker-started.json", {"pid": os.getpid(), "started_ns": time.time_ns(),
                                                                            "argv": sys.argv, "cwd": os.getcwd()})
                        contract.exclusive_write_bytes(output / "recovery-plan.json", raw_plan, mode=0o600); release.freeze(output / "recovery-plan.json")
                        sig_info, sig_raw = contract.stable_read_path(signature, max_size=build.MAX_PLAN)
                        build.need(signature.stat().st_uid == os.geteuid() and sig_info.mode in (0o400, 0o600), "recovery signature must be owner-only")
                        contract.exclusive_write_bytes(output / "recovery-plan.json.asc", sig_raw, mode=0o600); release.freeze(output / "recovery-plan.json.asc")
                        tools = build.verify_tools(bp)
                        env = dict(bp["environment"])
                        pk_plan = dict(bp, source=dict(bp["source"], public_key=plan["owner"]["public_key"]))
                        env = build.public_keyring(pk_plan, output, env)
                        # Optional Git index refresh and ambient configuration are
                        # outside this read-only source observation operation.
                        env |= {"GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_OPTIONAL_LOCKS": "0",
                                "GIT_TERMINAL_PROMPT": "0", "GIT_NO_REPLACE_OBJECTS": "1"}
                        verify_detached(bp, env, output, output / "recovery-plan.json.asc", output / "recovery-plan.json", "recovery-owner-signature", locks)
                        git = build.git_runner(bp, env); release.git = git
                        with contextlib.ExitStack() as held:
                            actual_locks = {"lane_session": lane, "source_session": source_lock, "attempt_session": original_lock}
                            for name, row in plan["locks"].items():
                                fd, _ = pin_original(held, row)
                                build.need(list(release.file_identity(os.fstat(fd))) == row["identity"], "pinned existing lock identity differs")
                                if name in actual_locks:
                                    build.need(release.file_identity(os.fstat(actual_locks[name])) == release.file_identity(os.fstat(fd)),
                                               "held flock no longer owns its named lock")
                            raw, inventory = retain_originals(held, plan, output)
                            request = original_contract(plan, bp, raw)
                            verify_detached(bp, env, output, output / "originals/build_signature", output / "originals/build_plan", "original-owner-signature", locks)
                            build.need(tools == request["tools"], "current tools differ from original build observations")
                            stage = "current-source-postcheck"
                            controller_before = verify_controller(plan, bp, git, env, output, "controller-before")
                            built_before, entries = build.verify_source(bp, git, env, output, "built-before", executed_controller=False)
                            build.need(built_before == request["source_before"], "current original source differs from build admission")
                            frozen = release.frozen_snapshot(source, entries, Path(bp["target_dir"]))
                            build.need(build.sha(build.canonical(frozen)) == plan["frozen_snapshot_sha256"], "original frozen source changed")
                            emissions = build.artifact_emissions(output / "originals/build_stdout", source, Path(bp["target_dir"]))
                            for name, _ in build.BINARIES:
                                actual = artifact.cargo_hash_path(Path(bp["target_dir"]) / "debug" / name, max_size=build.MAX_BINARY)
                                build.need(actual.sha256 == plan["native_outputs"][name]["sha256"] and actual.size == plan["native_outputs"][name]["size"],
                                           "original native output bytes differ")
                            stage = "current-artifact-capture"
                            rows = build.capture_artifacts(Path(bp["target_dir"]), output)
                            build.need(all(row["sha256"] == plan["native_outputs"][row["name"]]["sha256"]
                                           and row["size"] == plan["native_outputs"][row["name"]]["size"] for row in rows), "captured output differs from recovery authorization")
                            built_after, after_entries = build.verify_source(bp, git, env, output, "built-after", executed_controller=False)
                            controller_after = verify_controller(plan, bp, git, env, output, "controller-after")
                            build.need(built_after == built_before and after_entries == entries and controller_after == controller_before,
                                       "current source changed during recovery")
                            build.need(release.frozen_snapshot(source, entries, Path(bp["target_dir"])) == frozen
                                       and build.verify_tools(bp) == tools, "current frozen source/tools changed during recovery")
                            freshness(plan)
                            result = {**base, "original_cargo_exit": 0, "original_producer_exit": 1, "original_failure_preserved": True,
                                      "original_files": inventory, "recovery_owner_signature": {"path": str(output / "recovery-plan.json.asc"),
                                      "sha256": sig_info.sha256, "size": sig_info.size}, "original_request": request,
                                      "built_source_before": built_before, "built_source_after": built_after,
                                      "controller_source_before": controller_before, "controller_source_after": controller_after,
                                      "source_unchanged_during_recovery": True, "tools_unchanged_during_recovery": True,
                                      "artifacts": rows, "cargo_emissions": emissions, "finished_ns": time.time_ns()}
                        # Descriptor exit checks precede publication: no success
                        # record survives a late original replacement/mutation.
                        release.write_record(output / "custody.json", result)
                        release.freeze(output, directory=True)
                        return result
                    except Exception as error:
                        release.write_record(output / "recovery-failure.json", {**base, "stage": stage, "error_type": type(error).__name__,
                                                                                "finished_ns": time.time_ns()})
                        raise


def coordinate(plan, raw, signature, expected_sha, expected_signer):
    """Observe a real recovery worker and publish only after its natural exit 0."""
    build.need(build.sha(raw) == expected_sha and plan["owner"]["signer"] == expected_signer, "externally approved recovery identity differs")
    freshness(plan); verify_controller_bytes(plan)
    _, bp_raw = contract.stable_read_path(Path(plan["original_files"]["build_plan"]["path"]), max_size=build.MAX_PLAN)
    bp = build.validate_plan(parse_json(bp_raw))
    build.need(build.sha(bp_raw) == plan["original_files"]["build_plan"]["sha256"], "original owner plan differs")
    separate_outputs(plan, bp)
    before = build.verify_tools(bp)
    output = Path(plan["process_output_dir"])
    build.private_directory(output.parent)
    build.need(not os.path.lexists(output) and not os.path.lexists(Path(plan["output_dir"])), "fresh recovery/process outputs required")
    output = contract.create_fresh_directory(output, mode=0o700)
    with release.preparation_lock(output, purpose="native recovery process observer") as lock:
        contract.exclusive_write_bytes(output / "plan.json", raw, mode=0o600); release.freeze(output / "plan.json")
        info, signed = contract.stable_read_path(signature, max_size=build.MAX_PLAN)
        build.need(signature.stat().st_uid == os.geteuid() and info.mode in (0o400, 0o600), "recovery signature must be owner-only")
        contract.exclusive_write_bytes(output / "plan.json.asc", signed, mode=0o600); release.freeze(output / "plan.json.asc")
        argv = [bp["tools"]["python"]["path"], "-I", "-B", str(Path(__file__).resolve()), "worker", "--plan", str(output / "plan.json"),
                "--signature", str(output / "plan.json.asc"), "--expected-plan-sha256", expected_sha, "--expected-owner-signer", expected_signer]
        env = {"HOME": bp["environment"]["HOME"], "PATH": "/usr/bin:/bin", "LC_ALL": "C",
               "PYTHONNOUSERSITE": "1", "PYTHONDONTWRITEBYTECODE": "1"}
        release.write_record(output / "worker.request.json", {"argv": argv, "cwd": "/", "environment": env,
                                                             "plan_sha256": expected_sha, "controller_source": plan["controller_source"]})
        actual_exit = build.run_build(argv, env, output, (lock,), label="worker")
        release.freeze(output / "worker.stdout"); release.freeze(output / "worker.stderr")
        release.write_record(output / "worker.exit.json", {"actual_exit": actual_exit, "finished_ns": time.time_ns()})
        build.need(actual_exit == 0, "native recovery worker failed; actual exit/original logs retained")
        verify_controller_bytes(plan)
        build.need(build.verify_tools(bp) == before, "controller tools changed during recovery worker")
        custody_path = release.real_path(Path(plan["output_dir"]) / "custody.json")
        build.need(custody_path.parent.stat().st_uid == os.geteuid() and stat.S_IMODE(custody_path.parent.stat().st_mode) == 0o500,
                   "worker custody directory differs")
        info, payload = contract.stable_read_path(custody_path, max_size=16 * MAX_RECORD)
        result = parse_json(payload)
        build.need(custody_path.stat().st_uid == os.geteuid() and info.mode == 0o400 and result.get("schema") == CUSTODY_SCHEMA
                   and result.get("built_source") == plan["built_source"] and result.get("controller_source") == plan["controller_source"]
                   and result.get("plan_sha256") == expected_sha
                   and result.get("operation_id") == plan["operation_id"] and result.get("original_cargo_exit") == 0
                   and result.get("original_producer_exit") == 1 and result.get("original_failure_preserved") is True
                   and result.get("profile") == "dev" and all(result.get(k) is v for k, v in FALSE_FLAGS.items()), "worker custody identity differs")
        freshness(plan)
        exit_info = contract.stable_hash_path(output / "worker.exit.json", max_size=MAX_RECORD)
        result = {**result, "schema": RESULT_SCHEMA, "recovery_process_actual_exit": actual_exit,
                  "recovery_process_exit": {"path": str(output / "worker.exit.json"), "sha256": exit_info.sha256, "size": exit_info.size},
                  "worker_custody": {"path": str(Path(plan["output_dir"]) / "custody.json"), "sha256": info.sha256, "size": info.size}}
        release.write_record(output / "recovery-result.json", result)
        release.freeze(output, directory=True)
        return result


def main():
    """Expose plan inspection, actual coordination and its independently verified worker."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("plan-only", "recover", "worker"))
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--signature", type=Path)
    parser.add_argument("--expected-plan-sha256")
    parser.add_argument("--expected-owner-signer")
    args = parser.parse_args()
    try:
        plan, raw, _ = read_plan(args.plan)
        if args.action == "plan-only": sys.stdout.buffer.write(raw)
        else:
            build.need(args.signature is not None and args.expected_plan_sha256 is not None and args.expected_owner_signer is not None,
                       "execution requires detached signature and externally approved full owner/plan pins")
            fn = coordinate if args.action == "recover" else execute
            fn(plan, raw, release.real_path(build.absolute(str(args.signature))), args.expected_plan_sha256, args.expected_owner_signer)
    except (RuntimeError, OSError, ValueError) as error:
        print("[taira-native-carrier-recovery] failed: " + str(error), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
