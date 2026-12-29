#!/usr/bin/env python3
"""Import a prepared Taira release or invoke its verified native operator tools.

Requires Python 3.11+, Git, the selected GPG or OpenSSH verifiers and the
pinned OVH SSH route. The x86_64 Linux receiver requires noninteractive sudo
to root, Git, the source signature verifier and an existing private runtime root. Only signed public
source, all release executables and public receipts cross SSH.
A package for an in-place upgrade does not travel here. It holds five more programs
and files that this import does not carry; see docs/source/sumeragi_pq_archive.md.
Import never activates services. Explicit --native-plan delegates one operation
to imported iroha/kagami; native code alone owns deployment and recovery.
Guest credential files are passed as descriptors, never read by this transport.
See docs/source/taira_release_transfer.md for the closed public plan.
"""
from __future__ import annotations

import argparse
import base64
import contextlib
import fcntl
import hashlib
import importlib
import importlib.util
import json
import os
from pathlib import Path, PurePosixPath
import platform
import re
import select
import signal
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
import time
import threading
import types

sys.dont_write_bytecode = True
# Load the release helpers only after checking the local controller signature.
TARGET = "x86_64-unknown-linux-gnu"
PROVIDER = "ovh"
IDENTITIES = {"controller_commit", "controller_signer", "expected_commit", "expected_signer"}
SIGNER = re.compile(r"(?:[0-9A-F]{40}|[0-9A-F]{64}|SHA256:[A-Za-z0-9+/]{43})")
SCHEMA = "taira.release-transfer.v1"
RESULT_SCHEMA = "taira.release-transfer.completed.v1"
# The receiver loads only signed bootstrap modules. Keep the producer's
# ordered package identities here so it can check the receipt independently.
BINARIES = (
    ("iroha3d_taira", "irohad"),
    ("iroha", "iroha_cli"),
    ("sorafs-node", "sorafs_node"),
    ("kagami", "iroha_kagami"),
    ("attachment_sanitizer", "iroha_torii"),
    ("iroha-taira-connect", "iroha_torii"),
    ("taira_bootle_lantern_broker", "irohad"),
    ("sorafs_governance_dag", "irohad"),
    ("sorafs_external_software_signer", "irohad"),
)
NAMES, PACKAGES = zip(*BINARIES)
PROOF_NAMES = tuple("preparation/" + name for name in ("result.json", "request.json", "checks.json", "capture.json"))
PAYLOAD_NAMES = (*NAMES, "source.pack", "source-capture.json", *PROOF_NAMES)
BINARY_ROWS = slice(len(NAMES))
SOURCE_PACK = PAYLOAD_NAMES.index("source.pack")
PROOF_START = PAYLOAD_NAMES.index(PROOF_NAMES[0])
MAX_BINARY = 512 * 1024**2
MAX_PROOF = 16 * 1024**2
MAX_BOOTSTRAP = 4 * 1024**2
MAX_REPORT = 1024**2
CHUNK = 1024**2
TIMEOUT = 1800
HEADROOM = 2 * 1024**3
MODULES = ("release_artifact_contract", "taira_disk_capacity", "taira_source_capture",
           "taira_release_transfer")
CONTROLLERS = ("release_artifact_contract", "taira_cargo_cache", "taira_cargo_artifact",
               "taira_disk_capacity", "taira_source_capture", "taira_retry",
               "taira_release", "taira_release_transfer")
NATIVE_SCHEMA = "taira.native-invocation.v1"
NATIVE_RESULT_SCHEMA = "taira.native-invocation.result.v1"
NATIVE_RUNTIME = "/private/runtime/taira-public-reset"
NATIVE_OUTPUT_LIMIT = 256 * 1024
BASE_FIELDS = frozenset("commit signer_fingerprint native_check_scope native_incremental native_linker "
    "environment_sha256 native_environment_sha256 tree target profile jobs source_unchanged "
    "toolchain_unchanged source_snapshot_sha256 source_root source_output_target compiler_tools "
    "tools command release_qualified deployed".split())
# The producer adds exactly these fields to a release. None is optional.
RESULT_FIELDS = BASE_FIELDS | {"artifacts", "timings_seconds", "attempt", "resolved_features_sha256"}
# The five programs that only an in-place upgrade needs, by their fields in the request. One field
# stands for one Cargo run. Every reader of a completed import wants exactly the nine programs above.
IN_PLACE = {"seat_signer_command": ("taira-seat-sign",),
            "cut_run_command": ("taira-cut-run", "taira-verify-history", "taira-cut-transactions"),
            "checkpoint_check_command": ("taira-checkpoint-check",)}


class TransferError(ValueError):
    """Custody or transport admission failed; retain the partial evidence."""


def need(value, message):
    if not value:
        raise TransferError(message)


def canonical(value):
    return (json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False) + "\n").encode()


def decode(raw):
    def reject_constant(value):
        raise TransferError("non-finite JSON value")
    def unique(items):
        result = {}
        for key, value in items:
            need(key not in result, "duplicate JSON field")
            result[key] = value
        return result
    return json.loads(raw, object_pairs_hook=unique, parse_constant=reject_constant)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def digest(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value) is not None


def direct(value):
    need(isinstance(value, (str, Path)), "absolute direct path required")
    path = Path(value)
    need(path.is_absolute() and str(path) == str(value) and path == Path(os.path.normpath(path))
         and not any(ord(c) < 32 for c in str(path)) and path.resolve() == path,
         "absolute direct path required")
    return path


def identity(info):
    return tuple(getattr(info, key) for key in ("st_dev", "st_ino", "st_mode", "st_uid",
        "st_gid", "st_nlink", "st_size", "st_mtime_ns", "st_ctime_ns"))


def private_directory(path, *, mode=0o700):
    path = direct(path)
    for index, ancestor in enumerate((path, *path.parents)):
        info = ancestor.lstat()
        need(stat.S_ISDIR(info.st_mode) and info.st_uid in (0, os.geteuid())
             and not info.st_mode & 0o022, "unsafe directory ancestry")
        if index == 0:
            need(info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == mode,
                 "directory must have its exact private owner/mode")
    return path


def sync_directory(path):
    fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def fresh_directory(path):
    private_directory(path.parent)
    path.mkdir(mode=0o700)
    private_directory(path)
    sync_directory(path.parent)
    return path


@contextlib.contextmanager
def pinned(path, *, expected=None, maximum=MAX_REPORT, mode=None):
    path = direct(path)
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    try:
        before = os.fstat(fd)
        need(stat.S_ISREG(before.st_mode) and before.st_uid == os.geteuid()
             and before.st_nlink == 1 and not before.st_mode & 0o022
             and before.st_size <= maximum and identity(before) == identity(path.lstat()),
             "unsafe input custody")
        if mode is not None:
            need(stat.S_IMODE(before.st_mode) == mode, "input mode differs")
        def check_bytes():
            hasher, offset = hashlib.sha256(), 0
            while offset < before.st_size:
                data = os.pread(fd, min(CHUNK, before.st_size - offset), offset)
                need(data, "input truncated")
                hasher.update(data)
                offset += len(data)
            need(not os.pread(fd, 1, offset), "input grew")
            return hasher.hexdigest()
        observed = check_bytes()
        need(expected is None or observed == expected, "input digest differs")
        yield fd, before.st_size, observed
        need(identity(before) == identity(os.fstat(fd)) == identity(path.lstat())
             and check_bytes() == observed, "input changed during use")
    finally:
        os.close(fd)


def read(path, expected=None, *, maximum=MAX_REPORT, mode=None):
    with pinned(path, expected=expected, maximum=maximum, mode=mode) as (fd, size, _):
        raw = os.pread(fd, size + 1, 0)
        need(len(raw) == size, "input changed while reading")
        return raw


def write_new(path, raw, *, mode=0o400):
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
    try:
        view = memoryview(raw)
        while view:
            count = os.write(fd, view)
            need(count > 0, "write made no progress")
            view = view[count:]
        os.fchmod(fd, mode)
        os.fsync(fd)
    finally:
        os.close(fd)
    sync_directory(path.parent)


def validate_identities(plan):
    for role in ("controller", "expected"):
        commit, signer = plan[role + "_commit"], plan[role + "_signer"]
        need(isinstance(commit, str) and re.fullmatch(r"[0-9a-f]{40}", commit)
             and isinstance(signer, str) and SIGNER.fullmatch(signer),
             f"full {role} commit and signing-key fingerprint required")


def validate_plan(value):
    need(isinstance(value, dict) and set(value) == IDENTITIES | {
         "schema", "preparation", "guest_ssh", "runtime_root", "provider"}
         and value["schema"] == SCHEMA and value["provider"] == PROVIDER,
         "exact OVH transfer plan required")
    validate_identities(value)
    reference = value["preparation"]
    need(isinstance(reference, dict) and set(reference) == {"path", "sha256"}
         and digest(reference["sha256"]), "preparation path/digest required")
    for path in (reference["path"], value["runtime_root"]):
        # Remote paths are normalized here, but resolved only on their actual host.
        need(isinstance(path, str) and Path(path).is_absolute() and str(Path(path)) == path
             and path == os.path.normpath(path) and not any(ord(c) < 32 for c in path),
             "normalized absolute plan path required")
    validate_route_policy(value["guest_ssh"])
    return value


def validate_route_policy(route):
    route_text = json.dumps(route).lower()
    need(not any(word in route_text for word in ("macstadium", "vultr", "amazonaws", "aws.amazon")),
         "banned infrastructure is not an operational input")


def git_repository(root):
    """Return a Git reader with only the explicitly selected signature engines enabled."""
    root = direct(root)
    environment = {key: os.environ[key] for key in ("PATH", "HOME", "GNUPGHOME") if key in os.environ}
    environment.update(LC_ALL="C", GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null")
    # Disable alternate signature engines until a verified implementation is selected.
    prefix = ["/usr/bin/git", "--no-replace-objects", "-c", "gpg.ssh.program=/usr/bin/false",
              "-c", "gpg.openpgp.program=/usr/bin/false", "-c", "gpg.x509.program=/usr/bin/false"]

    def git(*args):
        result = subprocess.run([*prefix, *args], cwd=root, stdin=subprocess.DEVNULL,
                                capture_output=True, env=environment, timeout=60)
        need(result.returncode == 0, "signed source Git verification failed")
        return result.stdout

    need(git("rev-parse", "--show-toplevel").strip() == os.fsencode(root)
         and git("branch", "--show-current").strip() == b"optimizations",
         "canonical optimizations checkout required")
    return git, prefix, environment


def signed_tree(root, commit, signer, *, source_owner=None, controller_public_key=None):
    """Authenticate the controller first, then independently authenticate the release."""
    git, prefix, environment = git_repository(root)
    with contextlib.ExitStack() as stack:
        if signer.startswith("SHA256:"):
            if source_owner is not None:
                # Only the previously authenticated controller may supply this helper.
                source_owner.verify_ssh_commit(root, commit, signer)
            else:
                # Controller bootstrap cannot import the unverified source helper.
                need(controller_public_key is not None and direct(controller_public_key).suffix == ".pub",
                     "SSH controller requires --controller-public-key pointing to an OpenSSH .pub file")
                key = read(controller_public_key, maximum=16384).strip()
                fields = key.split()
                need(b"\n" not in key and b"\r" not in key and len(fields) >= 2
                     and re.fullmatch(rb"[A-Za-z0-9@._+-]+", fields[0])
                     and re.fullmatch(rb"[A-Za-z0-9+/]+=*", fields[1]), "expected a single OpenSSH public key")
                allowed = Path(stack.enter_context(tempfile.TemporaryDirectory())) / "allowed_signers"
                write_new(allowed, b'controller namespaces="git" ' + b" ".join(fields[:2]) + b"\n")
                prefix.extend(["-c", "gpg.format=ssh", "-c", "gpg.minTrustLevel=fully",
                               "-c", "gpg.ssh.program=/usr/bin/ssh-keygen",
                               "-c", "gpg.ssh.allowedSignersFile=" + str(allowed)])
        else:
            need(controller_public_key is None, "unexpected SSH key for GPG controller")
            gpg = shutil.which("gpg", path=environment.get("PATH"))
            need(gpg is not None, "GnuPG is required")
            gpg = Path(gpg).resolve(strict=True)
            info = gpg.stat()
            need(stat.S_ISREG(info.st_mode) and not info.st_mode & 0o022 and os.access(gpg, os.X_OK),
                 "GnuPG executable is unsafe")
            prefix.extend(["-c", "gpg.format=openpgp", "-c", "gpg.program=" + str(gpg),
                           "-c", "gpg.openpgp.program=" + str(gpg)])
        if source_owner is None or not signer.startswith("SHA256:"):
            git("verify-commit", commit)
            need(git("show", "--no-patch", "--format=%GF", commit).decode().strip() == signer,
                 "actual commit signer differs")
    return git("rev-parse", commit + "^{tree}").decode().strip()


def authenticated_modules(root, commit, signer, controller_public_key=None):
    """Pin the complete local controller closure to its own reviewed signature."""
    root = direct(root)
    tree = signed_tree(root, commit, signer, controller_public_key=controller_public_key)
    git, _, _ = git_repository(root)
    modules = {}
    for name in CONTROLLERS:
        relative = "scripts/" + name + ".py"
        path = root / relative
        raw = read(path, maximum=2 * 1024**2)
        need(raw == git("show", commit + ":" + relative), "controller differs from signed source: " + name)
        modules[name] = raw
    return tree, modules, load_signed_modules(modules, root)


def authenticate_release(plan, root, controller_public_key):
    controller = Path(__file__).resolve().parents[1]
    _, modules, loaded = authenticated_modules(controller, plan["controller_commit"],
                                              plan["controller_signer"], controller_public_key)
    tree = signed_tree(root, plan["expected_commit"], plan["expected_signer"],
                       source_owner=loaded["taira_source_capture"])
    return tree, modules, loaded


def load_signed_modules(modules, root):
    """Execute only the authenticated byte closure, never a cached/path-loaded controller."""
    need(set(modules) == set(CONTROLLERS), "controller byte closure differs")
    loaded = {}
    for name in CONTROLLERS:
        path = str(root / "scripts" / (name + ".py"))
        module = types.ModuleType(name)
        module.__file__ = path
        module.__spec__ = importlib.util.spec_from_loader(name, loader=None, origin=path)
        sys.modules[name] = module
        exec(compile(modules[name], path, "exec"), module.__dict__)
        loaded[name] = module
    return loaded


def preparation_checks_match(request, checks):
    """Preserve typed check evidence without making regression success deployment authority."""
    scope = request.get("native_check_scope")
    return (scope in ("basic", "full", "build-only")
            and isinstance(checks, dict)
            and type(checks.get("passed")) is bool
            and set(checks) == {"request", "passed"}
            and checks["request"] == request)


def admit_preparation(plan, loaded, tree, root):
    from release_artifact_contract import linux_gnu_elf_matches_target
    release = loaded["taira_release"]
    path = direct(plan["preparation"]["path"])
    need(path.name == "result.json", "preparation result.json required")
    output = private_directory(path.parent, mode=0o500)
    raw = read(path, plan["preparation"]["sha256"], maximum=16 * 1024**2, mode=0o400)
    result = decode(raw)
    need(release.canonical_json_bytes(result) == raw, "preparation result is not canonical")
    request = release.read_record(output / "request.json")
    extra = ", ".join(name for field, names in IN_PLACE.items() if field in request for name in names)
    need(not extra, f"this release holds {extra}: a package for an in-place upgrade does not travel by this script")
    need(set(request) == BASE_FIELDS | {"schema", "repo_root", "target_dir"}
         and request["schema"] == release.SESSION_SCHEMA, "current exact preparation request required")
    need(Path(request["repo_root"]) == root,
         "preparation belongs to a different checkout")
    need(preparation_checks_match(request, release.read_record(output / "checks.json")),
         "completed native qualification checkpoint differs")
    base = {key: request[key] for key in BASE_FIELDS}
    need(base["commit"] == plan["expected_commit"] and base["tree"] == tree
         and base["signer_fingerprint"] == plan["expected_signer"]
         and base["target"] == TARGET and base["profile"] == "release"
         and type(base["jobs"]) is int and base["jobs"] > 0
         and base["native_check_scope"] in ("basic", "full", "build-only")
         and base["source_unchanged"] is True and base["toolchain_unchanged"] is True
         and base["release_qualified"] is False and base["deployed"] is False,
         "successful matching maintained preparation required")
    release.verify_capture(result, base, output)
    need(read(output / result["attempt"] / "capture.json", maximum=16 * 1024**2, mode=0o400) == raw,
         "completed capture differs from result")
    entries = release.commit_entries(Path(request["repo_root"]), plan["expected_commit"])
    snapshot = release.frozen_snapshot(Path(base["source_root"]), entries, Path(request["target_dir"]))
    need(sha(release.canonical_json_bytes(snapshot)) == base["source_snapshot_sha256"],
         "captured source snapshot differs from preparation")
    for row in result["artifacts"]:
        need(type(row["size"]) is int and 20 <= row["size"] <= MAX_BINARY, "native artifact size exceeds role bound")
        with pinned(row["path"], expected=row["sha256"], maximum=MAX_BINARY, mode=0o500) as (fd, size, _):
            need(size == row["size"] and linux_gnu_elf_matches_target(os.pread(fd, 20, 0), base["target"]),
                 "prepared binary ELF differs from exact receipt target")
    return result


def import_name(request):
    return "release-import-" + request["commit"] + "-" + request["result_sha256"]


def allocation_plan(request, path, capacity):
    observed = capacity.inspect_filesystem(Path(path))
    bound = capacity.allocation_bound(request["allocation"]["bytes"], request["allocation"]["files"],
        request["allocation"]["directories"], observed["fragment_bytes"])
    return {"schema": capacity.PLAN_SCHEMA, "allocations": [
        {"path": path, "label": "complete inactive release import", **bound},
        {"path": path, "label": "filesystem operating headroom", "bytes": HEADROOM, "inodes": 1024}]}


def validate_request(request):
    need(isinstance(request, dict) and set(request) == {"schema", "commit", "tree", "signer_fingerprint",
        "result_sha256", "runtime_root", "rows", "allocation"} and request["schema"] == SCHEMA,
        "exact transfer request required")
    need(all(isinstance(request[key], str) for key in ("commit", "tree", "signer_fingerprint"))
         and re.fullmatch(r"[0-9a-f]{40}", request["commit"]) is not None
         and re.fullmatch(r"[0-9a-f]{40}", request["tree"]) is not None
         and SIGNER.fullmatch(request["signer_fingerprint"]) is not None
         and digest(request["result_sha256"]), "invalid transfer source identity")
    need(isinstance(request["rows"], list) and len(request["rows"]) == len(PAYLOAD_NAMES),
         "exact release payload rows required")
    limits = (MAX_BINARY,) * len(NAMES) + (4 * 1024**3, 64 * 1024**2) + (MAX_PROOF,) * len(PROOF_NAMES)
    for row, name, limit in zip(request["rows"], PAYLOAD_NAMES, limits, strict=True):
        need(isinstance(row, dict) and set(row) == {"name", "size", "sha256"}
             and row["name"] == name and type(row["size"]) is int and 0 < row["size"] <= limit
             and digest(row["sha256"]), "invalid payload row")
    result, _, _, capture = request["rows"][PROOF_START:]
    need(result["sha256"] == request["result_sha256"]
         and (result["sha256"], result["size"]) == (capture["sha256"], capture["size"]),
         "preparation result/capture payload binding differs")
    allocation = request["allocation"]
    need(isinstance(allocation, dict) and set(allocation) == {"bytes", "files", "directories"}
         and all(type(value) is int and 0 < value < 2**50 for value in allocation.values())
         and allocation["bytes"] >= sum(row["size"] for row in request["rows"]),
         "invalid allocation bound")
    return request


@contextlib.contextmanager
def import_lock(runtime_root):
    root = private_directory(runtime_root)
    fd = os.open(root / ".release-import.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        info = os.fstat(fd)
        need(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid() and info.st_nlink == 1
             and stat.S_IMODE(info.st_mode) == 0o600
             and identity(info) == identity((root / ".release-import.lock").lstat()), "unsafe import lock")
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield root
    finally:
        os.close(fd)


def capacity_probe(request, capacity):
    validate_request(request)
    with import_lock(request["runtime_root"]) as root:
        destination = root / import_name(request)
        reuse = os.path.lexists(destination)
        if reuse:
            private_directory(destination)
            need(read(destination / "request.json", mode=0o400) == canonical(request),
                 "existing import request differs")
            completed = decode(read(destination / "completed.json", mode=0o400))
            need(set(completed) == {"schema", "request_sha256", "binary_transfer", "source_transfer", "activated"}
                 and completed["schema"] == RESULT_SCHEMA and completed["activated"] is False
                 and completed["request_sha256"] == sha(canonical(request)),
                 "existing import is incomplete or belongs to another request")
            # Existing bytes already consume space. The import operation refuses
            # every write on this branch and reauthenticates all contents before
            # reporting success; this read only classifies additional allocation.
            plan = {"schema": capacity.PLAN_SCHEMA, "allocations": [{
                "path": request["runtime_root"], "label": "filesystem operating headroom",
                "bytes": HEADROOM, "inodes": 1024}]}
        else:
            plan = allocation_plan(request, request["runtime_root"], capacity)
        return {"plan": plan, "observation": capacity.evaluate(plan), "reuse": reuse}


def payload_mode(name):
    # Retained public-import retirement owns the transport pack as0600.
    # Captured source manifests remain read-only; source exports are unchanged.
    return 0o755 if name in NAMES else 0o600 if name == "source.pack" else 0o400


def payload_path(destination, name):
    need(name in PAYLOAD_NAMES, "unknown payload role")
    if name in PROOF_NAMES:
        return destination / name
    return destination / ("artifacts/bin" if name in NAMES else "source") / name


def expected_receipts(request, destination, facts):
    need(all(facts.get(key) is True for key in ("clean", "signature_verified", "object_inventory_verified"))
         and facts.get("commit") == request["commit"] and facts.get("tree") == request["tree"]
         and facts.get("signer_fingerprint") == request["signer_fingerprint"]
         and facts.get("source_root") == str(destination / "source/source")
         and all(facts.get(key) is False for key in ("activated", "history_included",
                 "runtime_files_transferred", "runtime_files_included")),
         "source owner did not verify the exact signed source")
    binary = {"commit": request["commit"], "destination": str(destination / "artifacts/bin"),
        "artifacts": request["rows"][BINARY_ROWS], "all_hashes_verified": True, "activated": False}
    source = {**facts, "commit": request["commit"], "tree": request["tree"],
        "source_root": str(destination / "source/source"), "result_sha256": request["result_sha256"],
        "activated": False, "runtime_files_transferred": False, "history_included": False}
    return binary, source


def verify_build_identity(build, request):
    """Bind the exact OVH target, preparation and every ELF role to the transfer."""
    from release_artifact_contract import canonical_json_bytes
    need(isinstance(build, dict) and set(build) == RESULT_FIELDS
         and sha(canonical_json_bytes(build)) == request["result_sha256"]
         and build["commit"] == request["commit"] and build["tree"] == request["tree"]
         and build["signer_fingerprint"] == request["signer_fingerprint"]
         and build["target"] == TARGET and build["profile"] == "release"
         and build["source_unchanged"] is True and build["toolchain_unchanged"] is True
         and build["release_qualified"] is False and build["deployed"] is False
         and build["native_check_scope"] in ("basic", "full", "build-only"), "native preparation identity differs")
    need(isinstance(build["artifacts"], list) and len(build["artifacts"]) == len(NAMES),
         "native preparation artifact census differs")
    for artifact, row, package in zip(build["artifacts"], request["rows"][BINARY_ROWS], PACKAGES, strict=True):
        need(isinstance(artifact, dict) and set(artifact) == {"name", "package", "path", "size", "sha256"}
             and artifact["package"] == package
             and {key: artifact[key] for key in ("name", "size", "sha256")} == row,
             "native preparation/import artifact differs")
    # The list stays with the producer, and admit_preparation compares it there.
    # The receiver does not get it, so it can check only the form of the digest.
    need(digest(build["resolved_features_sha256"]), "compiled feature list digest is malformed")


def verify_receiver_payloads(request, destination):
    """Recheck the pinned build and target on import and every reuse."""
    from release_artifact_contract import linux_gnu_elf_matches_target
    for row in request["rows"]:
        path = payload_path(destination, row["name"])
        with pinned(path, expected=row["sha256"], maximum=row["size"],
                    mode=payload_mode(row["name"])) as (fd, size, _):
            need(size == row["size"], "received payload size differs")
            if row["name"] in NAMES:
                need(linux_gnu_elf_matches_target(os.pread(fd, 20, 0), TARGET),
                     "imported ELF differs from OVH x86_64 target")
            elif row["name"] == "preparation/result.json":
                verify_build_identity(decode(os.pread(fd, size, 0)), request)


def verify_completed(request, destination, source_owner):
    for directory, names in (
        (destination, {"request.json", "artifacts", "source", "preparation", "completed.json"}),
        (destination / "artifacts", {"bin", "verified-manifest.json"}),
        (destination / "artifacts/bin", set(NAMES)),
        (destination / "source", {"source.pack", "source-capture.json", "source", "verified-manifest.json"}),
        (destination / "preparation", {"result.json", "request.json", "checks.json", "capture.json"}),
    ):
        private_directory(directory)
        need(set(os.listdir(directory)) == names, "completed import has missing or unexpected entries")
    need(read(destination / "request.json", mode=0o400) == canonical(request), "existing import request differs")
    verify_receiver_payloads(request, destination)
    facts = source_owner.verify_import(destination / "source/source", destination / "source/source-capture.json",
        request["commit"], request["tree"], request["signer_fingerprint"])
    binary, source = expected_receipts(request, destination, facts)
    need(read(destination / "artifacts/verified-manifest.json", mode=0o400) == canonical(binary)
         and read(destination / "source/verified-manifest.json", maximum=64 * 1024**2, mode=0o400) == canonical(source),
         "retained transfer receipt differs")
    completed = {"schema": RESULT_SCHEMA, "request_sha256": sha(canonical(request)),
        "binary_transfer": {"path": str(destination / "artifacts/verified-manifest.json"), "sha256": sha(canonical(binary))},
        "source_transfer": {"path": str(destination / "source/verified-manifest.json"), "sha256": sha(canonical(source))},
        "activated": False}
    need(read(destination / "completed.json", mode=0o400) == canonical(completed), "completion receipt differs")
    return {**completed, "binary": binary, "source": source}


def receive(request, stream, source_owner, capacity):
    """Consume the fixed bounded stream; publish receipts only after complete verification."""
    validate_request(request)
    with import_lock(request["runtime_root"]) as root:
        destination = root / import_name(request)
        if os.path.lexists(destination):
            private_directory(destination)
            # A repeated import still consumes and authenticates its exact stream;
            # it never repairs or overwrites retained bytes.
            completed = verify_completed(request, destination, source_owner)
            for row in request["rows"]:
                remaining, hasher = row["size"], hashlib.sha256()
                while remaining:
                    data = stream.read(min(CHUNK, remaining))
                    need(data and len(data) <= remaining, "truncated repeated transfer")
                    remaining -= len(data)
                    hasher.update(data)
                need(hasher.hexdigest() == row["sha256"], "repeated transfer digest differs")
            need(not stream.read(1), "unexpected trailing transfer bytes")
            return verify_completed(request, destination, source_owner)
        observation = capacity_probe_unlocked(request, capacity)
        need(observation["observation"]["passed"] is True, "insufficient guest capacity before import")
        fresh_directory(destination)
        write_new(destination / "request.json", canonical(request))
        fresh_directory(destination / "artifacts")
        fresh_directory(destination / "artifacts/bin")
        fresh_directory(destination / "source")
        fresh_directory(destination / "preparation")
        for row in request["rows"]:
            path = payload_path(destination, row["name"])
            fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
            try:
                remaining, hasher = row["size"], hashlib.sha256()
                while remaining:
                    data = stream.read(min(CHUNK, remaining))
                    need(data and len(data) <= remaining, "truncated transfer payload")
                    hasher.update(data)
                    remaining -= len(data)
                    view = memoryview(data)
                    while view:
                        count = os.write(fd, view)
                        need(count > 0, "payload write made no progress")
                        view = view[count:]
                need(hasher.hexdigest() == row["sha256"], "transferred payload digest differs")
                os.fchmod(fd, payload_mode(row["name"]))
                os.fsync(fd)
            finally:
                os.close(fd)
            sync_directory(path.parent)
        need(not stream.read(1), "unexpected trailing transfer bytes")
        source_owner.import_source(destination / "source/source.pack", destination / "source/source-capture.json",
            request["commit"], request["tree"], request["signer_fingerprint"], destination / "source/source")
        facts = source_owner.verify_import(destination / "source/source", destination / "source/source-capture.json",
            request["commit"], request["tree"], request["signer_fingerprint"])
        binary, source = expected_receipts(request, destination, facts)
        # Rehash all received inputs after source processing, before success publication.
        verify_receiver_payloads(request, destination)
        write_new(destination / "artifacts/verified-manifest.json", canonical(binary))
        write_new(destination / "source/verified-manifest.json", canonical(source))
        completed = {"schema": RESULT_SCHEMA, "request_sha256": sha(canonical(request)),
            "binary_transfer": {"path": str(destination / "artifacts/verified-manifest.json"), "sha256": sha(canonical(binary))},
            "source_transfer": {"path": str(destination / "source/verified-manifest.json"), "sha256": sha(canonical(source))},
            "activated": False}
        write_new(destination / "completed.json", canonical(completed))
        return verify_completed(request, destination, source_owner)


def capacity_probe_unlocked(request, capacity):
    plan = allocation_plan(request, request["runtime_root"], capacity)
    return {"plan": plan, "observation": capacity.evaluate(plan)}


class DeadlineReader:
    """Bound receiver stdin independently of the sender's SSH lifetime."""
    def __init__(self, stream, timeout):
        self.fd = stream.fileno()
        self.deadline = time.monotonic() + timeout

    def read(self, count):
        remaining = self.deadline - time.monotonic()
        need(remaining > 0 and select.select([self.fd], [], [], remaining)[0],
             "receiver stream deadline expired")
        return os.read(self.fd, min(count, CHUNK))


def remote_entry(envelope, stream):
    """Only the explicitly admitted OVH x86_64 Linux validator path may receive a release."""
    need(set(envelope) == {"operation", "request", "modules", "provider", "target"}
         and envelope["provider"] == PROVIDER and envelope["target"] == TARGET,
         "expected the OVH x86_64 transfer envelope")
    operation = envelope["operation"]
    need(operation in ("guest-capacity", "import", "native-exec"), "unknown transfer operation")
    need(sys.platform == "linux" and platform.machine() == "x86_64"
         and os.geteuid() == 0, "OVH receiver requires x86_64 Linux root")
    stream = DeadlineReader(stream, TIMEOUT if operation == "import" else 60)
    if operation != "import":
        need(not stream.read(1), "operation has unexpected payload")
    request = envelope["request"]
    if operation == "native-exec":
        need(isinstance(request, dict) and isinstance(request.get("build"), dict)
             and request["build"].get("target") == TARGET,
             "native invocation target differs from the admitted OVH host")
        return native_guest(request)
    capacity = importlib.import_module("taira_disk_capacity")
    if operation == "guest-capacity":
        return capacity_probe(request, capacity)
    return receive(request, stream, importlib.import_module("taira_source_capture"), capacity)


# A constant command reads one bounded authenticated module envelope, then leaves
# stdin available to the length-bounded binary protocol. No user command is accepted.
BOOTSTRAP = '''import sys,os,struct,json,base64,hashlib,types,select,time
deadline=time.monotonic()+60
def exact(n):
 parts=[]
 while n:
  left=deadline-time.monotonic()
  assert left>0 and select.select([0],[],[],left)[0], "bootstrap deadline expired"
  b=os.read(0,min(n,1048576));assert b, "truncated bootstrap"
  parts.append(b);n-=len(b)
 return b"".join(parts)
n=struct.unpack(">I",exact(4))[0]
assert 0<n<=4194304
raw=exact(n)
e=json.loads(raw)
names=("release_artifact_contract","taira_disk_capacity","taira_source_capture","taira_release_transfer")
assert set(e["modules"])==set(names)
for name in names:
 r=e["modules"][name];assert set(r)=={"source","sha256"}; b=base64.b64decode(r["source"],validate=True)
 assert hashlib.sha256(b).hexdigest()==r["sha256"]
 m=types.ModuleType(name);m.__file__="<signed-transfer>/"+name+".py";sys.modules[name]=m
 exec(compile(b,m.__file__,"exec"),m.__dict__)
result=sys.modules["taira_release_transfer"].remote_entry(e,sys.stdin.buffer)
print(json.dumps(result,sort_keys=True,separators=(",",":")))
'''


def remote_call(route, envelope, modules, output, retry, payloads=()):
    argv = list(retry.validate_ovh_guest(route))
    # Keep the approved sudo role. Stdin carries the framed binary stream.
    argv[-1] = retry.ovh_validator_command(BOOTSTRAP)
    envelope = {**envelope, "provider": PROVIDER, "target": TARGET, "modules": {name: {"source": base64.b64encode(modules[name]).decode(),
                                              "sha256": sha(modules[name])} for name in MODULES}}
    raw = canonical(envelope)
    need(len(raw) <= MAX_BOOTSTRAP, "remote bootstrap exceeds bound")
    started = time.monotonic()
    timeout = (envelope["request"]["plan"]["timeout_seconds"] + 30
               if envelope["operation"] == "native-exec" else
               TIMEOUT if envelope["operation"] == "import" else 60)
    with (output.with_suffix(".stdout")).open("xb") as stdout, (output.with_suffix(".stderr")).open("xb") as stderr:
        os.chmod(stdout.name, 0o600)
        os.chmod(stderr.name, 0o600)
        ssh_env = {key: os.environ[key] for key in ("PATH", "HOME", "SSH_AUTH_SOCK") if key in os.environ}
        with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=stdout, stderr=stderr,
                              env=ssh_env, umask=0o077) as process:
            def send(data):
                view = memoryview(data)
                while view:
                    need(time.monotonic() - started < timeout, "transfer deadline expired")
                    _, ready, _ = select.select([], [process.stdin], [], min(5, timeout))
                    need(os.fstat(stdout.fileno()).st_size <= MAX_REPORT
                         and os.fstat(stderr.fileno()).st_size <= MAX_REPORT,
                         "remote diagnostics exceed bound")
                    if not ready:
                        continue
                    try:
                        count = os.write(process.stdin.fileno(), view[:CHUNK])
                    except BlockingIOError:
                        continue
                    need(count > 0, "transport made no progress")
                    view = view[count:]
            os.set_blocking(process.stdin.fileno(), False)
            try:
                send(struct.pack(">I", len(raw)) + raw)
                for row, path in payloads:
                    with pinned(path, expected=row["sha256"], maximum=row["size"]) as (fd, size, _):
                        need(size == row["size"], "sender payload size differs")
                        offset = 0
                        while offset < size:
                            data = os.pread(fd, min(CHUNK, size - offset), offset)
                            need(data, "sender payload truncated")
                            send(data)
                            offset += len(data)
                process.stdin.close()
                while process.poll() is None:
                    need(time.monotonic() - started < timeout, "transfer deadline expired")
                    need(os.fstat(stdout.fileno()).st_size <= MAX_REPORT
                         and os.fstat(stderr.fileno()).st_size <= MAX_REPORT,
                         "remote diagnostics exceed bound")
                    try:
                        process.wait(timeout=min(5, max(0.01, timeout - (time.monotonic() - started))))
                    except subprocess.TimeoutExpired:
                        continue
                code = process.returncode
            except BaseException:
                if not process.stdin.closed:
                    process.stdin.close()
                # Only this invocation's SSH child is stopped on a bounded failure.
                process.kill()
                process.wait()
                raise
            need(code == 0, "remote transfer stopped; retain its stderr and partial import")
    result_raw = read(output.with_suffix(".stdout"), maximum=MAX_REPORT)
    return decode(result_raw)


def preparation_payloads(plan, build, root):
    """Carry exact qualified-check or explicitly unqualified build-only evidence."""
    from release_artifact_contract import canonical_json_bytes
    output = direct(plan["preparation"]["path"]).parent
    private_directory(output, mode=0o500)
    attempt = build.get("attempt")
    need(isinstance(attempt, str) and re.fullmatch(r"attempts/[0-9]{6}", attempt),
         "invalid completed preparation attempt")
    private_directory(output / attempt, mode=0o500)
    paths = (output / "result.json", output / "request.json", output / "checks.json",
             output / attempt / "capture.json")
    raw = [read(path, maximum=MAX_PROOF, mode=0o400) for path in paths]
    records = [decode(value) for value in raw[:3]]
    need(all(canonical_json_bytes(record) == value for record, value in zip(records, raw)),
         "preparation proof is not canonical")
    result, request, checks = records
    need(result == build and sha(raw[0]) == plan["preparation"]["sha256"] and raw[3] == raw[0],
         "preparation result/capture changed before transport")
    need(isinstance(request, dict) and set(request) == BASE_FIELDS | {"schema", "repo_root", "target_dir"}
         and request["schema"] == "taira.local-preparation.v1"
         and all(request[key] == build[key] for key in BASE_FIELDS)
         and Path(request["repo_root"]) == root
         and preparation_checks_match(request, checks),
         "preparation request/checkpoint changed before transport")
    return [({"name": name, "size": len(value), "sha256": sha(value)}, path)
            for name, value, path in zip(PROOF_NAMES, raw, paths)]


def make_request(plan, build, exported, root):
    rows = [{key: row[key] for key in ("name", "size", "sha256")} for row in build["artifacts"]]
    payloads = [(row, Path(original["path"])) for row, original in zip(rows, build["artifacts"])]
    for name, path in (("source.pack", Path(exported["pack_path"])),
                       ("source-capture.json", Path(exported["manifest_path"]))):
        with pinned(path, maximum=4 * 1024**3) as (_, size, checksum):
            row = {"name": name, "size": size, "sha256": checksum}
        rows.append(row)
        payloads.append((row, path))
    proof_payloads = preparation_payloads(plan, build, root)
    rows.extend(row for row, _ in proof_payloads)
    payloads.extend(proof_payloads)
    source_bytes = exported["source_bytes"]
    source_files = exported["file_count"]
    objects = exported["object_count"]
    manifest = decode(read(exported["manifest_path"], exported["manifest_sha256"],
                           maximum=64 * 1024**2, mode=0o400))
    directories = {"."}
    for entry in manifest["entries"]:
        directories.update(str(parent) for parent in PurePosixPath(entry["path"]).parents)
        if entry["mode"] == "160000":
            directories.add(entry["path"])
    need(all(type(value) is int and value >= 0 for value in (source_bytes, source_files, objects)),
         "source owner allocation census missing")
    transport_bytes = sum(row["size"] for row in rows[SOURCE_PACK:PROOF_START])
    request = {"schema": SCHEMA, "commit": build["commit"], "tree": build["tree"],
        "signer_fingerprint": plan["expected_signer"], "result_sha256": plan["preparation"]["sha256"],
        "runtime_root": plan["runtime_root"], "rows": rows,
        "allocation": {"bytes": sum(row["size"] for row in rows) + 2 * source_bytes
                                + 2 * transport_bytes + 128 * objects + 64 * 1024**2,
                       "files": 2 * source_files + len(rows) + 256,
                       "directories": 2 * len(directories) + 1 + 256}}
    return validate_request(request), payloads


@contextlib.contextmanager
def progress(label):
    started, stopped = time.monotonic(), threading.Event()
    print(f"[taira-transfer] start {label}", flush=True)
    def heartbeat():
        while not stopped.wait(30):
            print(f"[taira-transfer] {label} running ({time.monotonic() - started:.0f}s)", flush=True)
    worker = threading.Thread(target=heartbeat, daemon=True)
    worker.start()
    try:
        yield
    finally:
        stopped.set()
        worker.join()
        print(f"[taira-transfer] finished {label} ({time.monotonic() - started:.1f}s)", flush=True)


def transfer(plan, root, output, controller_public_key=None):
    plan = validate_plan(plan)
    with progress("signed controller admission"):
        tree, modules, loaded = authenticate_release(plan, root, controller_public_key)
    return loaded["taira_release_transfer"].transfer_admitted(plan, root, output, tree, modules, loaded)


def transfer_admitted(plan, root, output, tree, modules, loaded):
    """Continue only in the driver freshly loaded from its authenticated signed bytes."""
    with progress("completed preparation admission"):
        build = admit_preparation(plan, loaded, tree, root)
    retry, source_owner = loaded["taira_retry"], loaded["taira_source_capture"]
    retry.validate_ovh_guest(plan["guest_ssh"])
    output = fresh_directory(direct(output))
    write_new(output / "plan.json", canonical(plan))
    with progress("signed source capture"):
        exported = source_owner.export_source(Path(root), plan["expected_commit"], tree,
                                             plan["expected_signer"], output / "source-capture")
    request, payloads = make_request(plan, build, exported, root)
    write_new(output / "request.json", canonical(request))
    preliminary = request["allocation"]["bytes"] + HEADROOM
    guest = remote_call(plan["guest_ssh"], {"operation": "guest-capacity", "request": request},
                        modules, output / "guest-capacity", retry)
    need(type(guest.get("reuse")) is bool
         and guest.get("observation", {}).get("schema") == "taira.disk-capacity.result.v1"
         and guest["observation"].get("passed") is True and guest["observation"].get("errors") == [],
         "insufficient guest import capacity")
    allocations = loaded["taira_disk_capacity"].validate_plan(guest["plan"])
    need(all(row["path"] == request["runtime_root"] for row in allocations)
         and len(allocations) == (1 if guest["reuse"] else 2), "guest capacity path/census differs")
    required = sum(row["bytes"] for row in allocations)
    need(required >= (HEADROOM if guest["reuse"] else preliminary),
         "guest capacity omitted declared payload/reserve")
    with progress("inactive guest import"):
        completed = remote_call(plan["guest_ssh"], {"operation": "import", "request": request},
                                modules, output / "import", retry, payloads)
    destination = Path(plan["runtime_root"]) / import_name(request)
    binary = {"commit": request["commit"], "destination": str(destination / "artifacts/bin"),
              "artifacts": request["rows"][BINARY_ROWS], "all_hashes_verified": True, "activated": False}
    need(completed.get("schema") == RESULT_SCHEMA and completed.get("request_sha256") == sha(canonical(request))
         and completed.get("binary") == binary and completed.get("activated") is False,
         "receiver completion identity differs")
    retry.validate_artifact_receipts(build, completed["binary"], completed["source"])
    source = completed["source"]
    need(source.get("source_root") == str(destination / "source/source")
         and source.get("result_sha256") == request["result_sha256"]
         and source.get("signer_fingerprint") == request["signer_fingerprint"]
         and source.get("sha256") == request["rows"][SOURCE_PACK]["sha256"]
         and source.get("size") == request["rows"][SOURCE_PACK]["size"]
         and source.get("source_bytes") == exported["source_bytes"]
         and source.get("file_count") == exported["file_count"]
         and source.get("runtime_files_included") is False,
         "receiver source receipt differs from exact exported source")
    for key in ("binary", "source"):
        receipt = completed[key + "_transfer"]
        expected_path = destination / ("artifacts" if key == "binary" else "source") / "verified-manifest.json"
        need(receipt == {"path": str(expected_path), "sha256": sha(canonical(completed[key]))}, "receipt path/digest differs")
        write_new(output / (key + "-transfer.json"), canonical(completed[key]))
    write_new(output / "completed.json", canonical(completed))
    return completed


def native_path(value):
    need(isinstance(value, str) and value.startswith("/") and str(PurePosixPath(value)) == value
         and os.path.normpath(value) == value and not re.search(r"[\x00-\x1f\x7f]", value),
         "normalized absolute native path required")
    return Path(value)


def native_reference(value):
    need(isinstance(value, dict) and set(value) == {"path", "sha256"} and digest(value["sha256"]),
         "native public reference requires path and digest")
    native_path(value["path"])


def validate_native_plan(plan):
    need(isinstance(plan, dict) and set(plan) == IDENTITIES | {
         "schema", "provider", "invocation_id", "descriptor", "preparation", "import_request",
         "import_completed", "program", "argv", "files", "stdout_file", "timeout_seconds"}
         and plan["schema"] == NATIVE_SCHEMA and plan["provider"] == PROVIDER,
         "exact OVH native invocation plan required")
    validate_identities(plan)
    need(isinstance(plan["invocation_id"], str) and re.fullmatch(r"[0-9a-f]{32}", plan["invocation_id"]),
         "native invocation identity differs")
    for key in ("descriptor", "preparation", "import_request", "import_completed"):
        native_reference(plan[key])
    need(plan["program"] in ("iroha", "kagami"), "only imported iroha and kagami may execute")
    need(isinstance(plan["argv"], list) and 0 < len(plan["argv"]) <= 128
         and all(isinstance(arg, str) and len(arg.encode()) <= 8192
                 and not re.search(r"[\x00-\x1f\x7f]", arg) for arg in plan["argv"])
         and sum(len(arg.encode()) for arg in plan["argv"]) <= 64 * 1024, "native argv exceeds bound")
    need(type(plan["timeout_seconds"]) is int and 1 <= plan["timeout_seconds"] <= 86400,
         "native deadline must be 1 through 86400 seconds")
    need(isinstance(plan["files"], list) and len(plan["files"]) <= 16, "native FD census exceeds bound")
    descriptors = set()
    for entry in plan["files"]:
        need(isinstance(entry, dict) and set(entry) == {"fd", "path"}
             and type(entry["fd"]) is int and 3 <= entry["fd"] <= 65535
             and entry["fd"] not in descriptors, "native FD mapping is invalid or repeated")
        descriptors.add(entry["fd"])
        path = native_path(entry["path"])
        need(path.is_relative_to(NATIVE_RUNTIME) and path != Path(NATIVE_RUNTIME),
             "native input escaped private runtime")
    if plan["stdout_file"] is not None:
        path = native_path(plan["stdout_file"])
        need(path.is_relative_to(NATIVE_RUNTIME) and path != Path(NATIVE_RUNTIME)
             and all(entry["path"] != str(path) for entry in plan["files"]),
             "native stdout escaped runtime or aliases an input")
    return plan


def admit_native_records(plan, tree, build, request, completed):
    """Join bounded public receipts, not all imported payloads or the source tree."""
    validate_request(request)
    need(request["runtime_root"] == NATIVE_RUNTIME and request["commit"] == plan["expected_commit"]
         and request["tree"] == tree and request["signer_fingerprint"] == plan["expected_signer"]
         and request["result_sha256"] == plan["preparation"]["sha256"], "native import identity differs")
    verify_build_identity(build, request)
    destination = Path(NATIVE_RUNTIME) / import_name(request)
    need(isinstance(completed, dict) and set(completed) == {"schema", "request_sha256",
         "binary_transfer", "source_transfer", "activated", "binary", "source"},
         "native import completion shape differs")
    binary, source = expected_receipts(request, destination, completed["source"])
    expected = {"schema": RESULT_SCHEMA, "request_sha256": sha(canonical(request)),
        "binary_transfer": {"path": str(destination / "artifacts/verified-manifest.json"),
                            "sha256": sha(canonical(binary))},
        "source_transfer": {"path": str(destination / "source/verified-manifest.json"),
                            "sha256": sha(canonical(source))}, "activated": False,
        "binary": binary, "source": source}
    need(completed == expected, "native completed import receipts differ")
    return destination


@contextlib.contextmanager
def native_file(path, *, output=False):
    """Open through held no-follow directories; never read runtime secret bytes."""
    path = native_path(str(path))
    need(path.is_relative_to(NATIVE_RUNTIME) and path != Path(NATIVE_RUNTIME), "native file escaped runtime")
    directory = os.open("/", os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
    opened = None
    try:
        for part in path.parts[1:-1]:
            child = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC,
                            dir_fd=directory)
            os.close(directory)
            directory = child
            info = os.fstat(directory)
            need(info.st_uid in (0, os.geteuid()) and not info.st_mode & 0o022, "unsafe native file ancestry")
        parent = os.fstat(directory)
        need(parent.st_uid == os.geteuid() and stat.S_IMODE(parent.st_mode) == 0o700,
             "native file parent must be owner-private")
        flags = os.O_NOFOLLOW | os.O_CLOEXEC | os.O_NONBLOCK
        flags |= (os.O_WRONLY | os.O_CREAT | os.O_EXCL) if output else os.O_RDONLY
        opened = os.open(path.name, flags, 0o600, dir_fd=directory)
        info = os.fstat(opened)
        need(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid() and info.st_nlink == 1
             and stat.S_IMODE(info.st_mode) in (0o400, 0o600), "unsafe native runtime file custody")
        if output:
            os.fsync(directory)
        yield opened
        if output:
            os.fsync(opened)
    finally:
        if opened is not None:
            os.close(opened)
        os.close(directory)


def exec_native_fd(executable, argv, environment):
    os.execve(executable, argv, environment)


def native_child(executable, program, plan, inputs, private_stdout, attempt, private_stderr=None):
    """Bound one owned child; timeout never asserts that native mutations did not happen."""
    protected, pipes, pid = [], [], None
    floor = max([2, *(entry["fd"] for entry in plan["files"])]) + 1
    def protect(fd):
        copy = fcntl.fcntl(fd, fcntl.F_DUPFD_CLOEXEC, floor)
        protected.append(copy)
        return copy
    try:
        image = protect(executable)
        mapped = [(entry["fd"], protect(fd)) for entry, fd in zip(plan["files"], inputs)]
        null = os.open("/dev/null", os.O_RDONLY | os.O_CLOEXEC)
        try:
            child_stdin = protect(null)
        finally:
            os.close(null)
        if private_stdout is None:
            outgoing, incoming = os.pipe()
            pipes.append(("stdout", outgoing))
            try:
                child_stdout = protect(incoming)
            finally:
                os.close(incoming)
        else:
            child_stdout = protect(private_stdout)
        if private_stderr is None:
            outgoing, incoming = os.pipe()
            pipes.append(("stderr", outgoing))
            try:
                child_stderr = protect(incoming)
            finally:
                os.close(incoming)
        else:
            child_stderr = protect(private_stderr)
        write_new(attempt / "started.json", canonical({"schema": NATIVE_SCHEMA,
                  "invocation_id": plan["invocation_id"], "operation_may_have_started": True}))
        pid = os.fork()
        if pid == 0:
            try:
                os.setsid()
                os.dup2(child_stdin, 0)
                os.dup2(child_stdout, 1)
                os.dup2(child_stderr, 2)
                for target, source in mapped:
                    os.dup2(source, target, inheritable=True)
                keep = {0, 1, 2, image, *(target for target, _ in mapped)}
                for name in os.listdir("/proc/self/fd"):
                    fd = int(name)
                    if fd not in keep:
                        try:
                            os.close(fd)
                        except OSError:
                            pass  # The descriptor used by listdir itself is already closed.
                os.chdir(NATIVE_RUNTIME)
                exec_native_fd(image, [str(program), *plan["argv"]],
                    {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                     "HOME": NATIVE_RUNTIME, "LC_ALL": "C"})
            except BaseException:
                os.write(2, b"native executable launch failed\n")
            os._exit(126)
        for fd in protected:
            os.close(fd)
        protected.clear()
        buffers = {name: bytearray() for name, _ in pipes}
        truncated = {name: False for name, _ in pipes}
        active = {fd: name for name, fd in pipes}
        for fd in active:
            os.set_blocking(fd, False)
        deadline, status, timed_out = time.monotonic() + plan["timeout_seconds"], None, False
        while status is None:
            if time.monotonic() >= deadline:
                # Only this invocation's direct child is stopped, never a process
                # group, validator, service, or work started by the native owner.
                os.kill(pid, signal.SIGKILL)
                _, status = os.waitpid(pid, 0)
                timed_out = True
                break
            ready, _, _ = select.select(list(active), [], [], min(0.1, max(0, deadline - time.monotonic())))
            for fd in ready:
                data = os.read(fd, CHUNK)
                if not data:
                    del active[fd]
                    continue
                name = active[fd]
                room = NATIVE_OUTPUT_LIMIT - len(buffers[name])
                buffers[name].extend(data[:room])
                truncated[name] |= len(data) > room
            child, observed = os.waitpid(pid, os.WNOHANG)
            if child:
                status = observed
        # Drain only immediately available bytes; descendants may retain pipes.
        for fd, name in list(active.items()):
            for _ in range(2):
                try:
                    data = os.read(fd, CHUNK)
                except BlockingIOError:
                    break
                if not data:
                    break
                room = NATIVE_OUTPUT_LIMIT - len(buffers[name])
                buffers[name].extend(data[:room])
                truncated[name] |= len(data) > room
            else:
                truncated[name] = True
        for name, data in buffers.items():
            write_new(attempt / name, bytes(data), mode=0o600)
        return {"state": "indeterminate" if timed_out else "process-exited",
                "exit_code": os.waitstatus_to_exitcode(status), "timed_out": timed_out,
                "stdout_base64": base64.b64encode(buffers.get("stdout", b"")).decode(),
                "stderr_base64": base64.b64encode(buffers.get("stderr", b"")).decode(),
                "output_truncated": truncated, "private_stdout": plan["stdout_file"]}
    finally:
        for fd in protected:
            os.close(fd)
        for _, fd in pipes:
            os.close(fd)


def native_guest(value):
    from release_artifact_contract import linux_gnu_elf_matches_target
    need(isinstance(value, dict) and set(value) == {"plan", "tree", "build", "import_request", "completed"},
         "native request shape differs")
    plan = validate_native_plan(value["plan"])
    request, completed = value["import_request"], value["completed"]
    destination = admit_native_records(plan, value["tree"], value["build"], request, completed)
    private_directory(destination)
    need(read(destination / "request.json", mode=0o400) == canonical(request), "guest import request differs")
    for row in request["rows"][PROOF_START:]:
        read(payload_path(destination, row["name"]), row["sha256"], maximum=MAX_PROOF, mode=0o400)
    for name in ("binary", "source"):
        receipt = completed[name + "_transfer"]
        need(read(receipt["path"], receipt["sha256"], maximum=64 * 1024**2, mode=0o400)
             == canonical(completed[name]), "guest import receipt differs")
    need(read(destination / "completed.json", mode=0o400)
         == canonical({key: completed[key] for key in completed if key not in ("binary", "source")}),
         "guest import completion differs")
    attempts = Path(NATIVE_RUNTIME) / "native-invocations"
    private_directory(Path(NATIVE_RUNTIME))
    if not attempts.exists():
        attempts.mkdir(mode=0o700)
        sync_directory(attempts.parent)
    private_directory(attempts)
    attempt = fresh_directory(attempts / plan["invocation_id"])
    write_new(attempt / "request.json", canonical(value))
    row = next(row for row in request["rows"][BINARY_ROWS] if row["name"] == plan["program"])
    program = destination / "artifacts/bin" / row["name"]
    private_directory(program.parent)
    with pinned(program, expected=row["sha256"], maximum=row["size"], mode=0o755) as (image, size, _), \
         contextlib.ExitStack() as stack:
        header = os.pread(image, 20, 0)
        need(size == row["size"] and linux_gnu_elf_matches_target(header, value["build"]["target"]),
             "selected native executable ELF differs from exact receipt target")
        need(os.execve in os.supports_fd, "native execution requires descriptor exec support")
        inputs = [stack.enter_context(native_file(entry["path"])) for entry in plan["files"]]
        stdout = None if plan["stdout_file"] is None else stack.enter_context(native_file(plan["stdout_file"], output=True))
        stderr = None if stdout is None else stack.enter_context(native_file(attempt / "stderr", output=True))
        result = {"schema": NATIVE_RESULT_SCHEMA, "invocation_id": plan["invocation_id"],
                  "plan_sha256": sha(canonical(plan)), "program": plan["program"],
                  "executable_sha256": row["sha256"], "guest_attempt": str(attempt),
                  **native_child(image, program, plan, inputs, stdout, attempt, stderr)}
        if stdout is not None:
            os.fsync(stdout)
            os.fsync(stderr)
        write_new(attempt / "result.json", canonical(result))
    return result


def invoke_native(plan, root, output, controller_public_key=None):
    plan = validate_native_plan(plan)
    tree, modules, loaded = authenticate_release(plan, root, controller_public_key)
    return loaded["taira_release_transfer"].invoke_native_admitted(plan, output, tree, modules, loaded, root)


def invoke_native_admitted(plan, output, tree, modules, loaded, root):
    def record(key, mode=0o400):
        reference = plan[key]
        return decode(read(reference["path"], reference["sha256"], maximum=MAX_PROOF, mode=mode))
    descriptor = record("descriptor", mode=0o600)
    need(descriptor.get("schema") == "taira.runtime-deployment.v1"
         and descriptor.get("provider") == PROVIDER and not {"backing_ssh", "backing_path"} & descriptor.keys()
         and descriptor.get("runtime_root") == NATIVE_RUNTIME
         and descriptor.get("public_origin") == "https://taira.sora.org", "approved descriptor identity differs")
    retry = loaded["taira_retry"]
    validate_route_policy([descriptor["guest_ssh"], descriptor["edge_ssh"]])
    retry.validate_ovh_routes(descriptor["guest_ssh"], descriptor["edge_ssh"])
    build, request, completed = record("preparation"), record("import_request"), record("import_completed")
    admit_native_records(plan, tree, build, request, completed)
    proofs = preparation_payloads(plan, build, root)
    need([row for row, _ in proofs] == request["rows"][PROOF_START:], "native qualification proof pins differ")
    value = {"plan": plan, "tree": tree, "build": build, "import_request": request, "completed": completed}
    output = fresh_directory(direct(output))
    write_new(output / "plan.json", canonical(plan))
    write_new(output / "started.json", canonical({"schema": NATIVE_SCHEMA,
              "invocation_id": plan["invocation_id"], "plan_sha256": sha(canonical(plan)),
              "state": "dispatching", "operation_may_have_started": True}))
    try:
        result = remote_call(descriptor["guest_ssh"], {"operation": "native-exec", "request": value},
                             modules, output / "native", retry)
        row = next(row for row in request["rows"][BINARY_ROWS] if row["name"] == plan["program"])
        need(isinstance(result, dict) and result.get("schema") == NATIVE_RESULT_SCHEMA
             and result.get("invocation_id") == plan["invocation_id"]
             and result.get("plan_sha256") == sha(canonical(plan))
             and result.get("program") == plan["program"] and result.get("executable_sha256") == row["sha256"]
             and result.get("state") in ("process-exited", "indeterminate")
             and type(result.get("exit_code")) is int, "native result identity differs")
    except BaseException:
        write_new(output / "result.json", canonical({"schema": NATIVE_RESULT_SCHEMA,
                  "invocation_id": plan["invocation_id"], "plan_sha256": sha(canonical(plan)),
                  "state": "indeterminate", "exit_code": None,
                  "guest_attempt": str(Path(NATIVE_RUNTIME) / "native-invocations" / plan["invocation_id"])}))
        raise TransferError("native transport/observation failed; inspect retained evidence; do not replay") from None
    write_new(output / "result.json", canonical(result))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    operation = parser.add_mutually_exclusive_group(required=True)
    operation.add_argument("--plan", type=Path, help="closed owner-private public transfer plan; import only")
    operation.add_argument("--native-plan", type=Path, help="explicit one-shot invocation of imported iroha/kagami")
    parser.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parents[1],
                        help="absolute optimizations checkout used for the signed candidate preparation")
    parser.add_argument("--controller-public-key", type=Path,
                        help="direct absolute OpenSSH .pub file for an SSH-signed controller")
    parser.add_argument("--output-dir", required=True, type=Path, help="fresh evidence directory under an existing private parent")
    args = parser.parse_args()
    os.umask(0o077)
    selected = args.native_plan if args.native_plan is not None else args.plan
    run = invoke_native if args.native_plan is not None else transfer
    result = run(decode(read(selected, mode=0o600)), args.repo_root, args.output_dir, args.controller_public_key)
    print(json.dumps(result, sort_keys=True))
    if args.native_plan is not None and (result["state"] != "process-exited" or result["exit_code"] != 0):
        raise SystemExit(2)


if __name__ == "__main__":
    try:
        main()
    except (TransferError, OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"taira-release-transfer: {error}", file=sys.stderr)
        raise SystemExit(2) from None
