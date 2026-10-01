#!/usr/bin/env python3
"""Authenticate a new baseline for an already running four-peer Taira ledger.

Python 3.11+, native Git/GPG and public signing-key exports are required.
``plan-only`` validates a local closed intent; ``inspect`` authenticates public
source/build inputs without contacting nodes. ``apply`` runs only as Linux root
on the exact owner-approved boot, under the existing deployment locks. It makes
GET requests on the four approved loopback ports and invokes an independently
owner-authorized native finality verifier. Private configuration is passed only
to native hashing/config-check children. No signing, reset, service action,
selector change, historical stop/restore receipt, or release qualification is
provided. Failed operation directories are retained and cannot be reused.
"""
from __future__ import annotations

import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import secrets
import stat
import subprocess
import sys
import tempfile
import time
import types

HERE = Path(__file__).resolve().parent
LOADED_SOURCE = {"taira_adoption.py": Path(__file__).read_bytes()}


def _source_module(name):
    """Load explicit source bytes, never an adjacent cached bytecode module."""
    path = HERE / (name + ".py")
    raw = path.read_bytes()
    value = types.ModuleType(name)
    value.__file__ = str(path)
    sys.modules[name] = value
    LOADED_SOURCE[path.name] = raw
    exec(compile(raw, str(path), "exec"), value.__dict__)
    return value


_source_module("release_artifact_contract")
observation = _source_module("taira_seed_observation")
source = _source_module("taira_source_capture")
guest = _source_module("taira_update_guest")

PLAN_SCHEMA = "taira.ledger-adoption.plan.v1"
BASELINE_SCHEMA = "taira.ledger-adoption.baseline.v1"
MODULES = ("taira_adoption.py", "taira_seed_observation.py",
           "taira_source_capture.py", "taira_update_guest.py", "release_artifact_contract.py")
MAX_PUBLIC = 8 * 1024**2
MAX_OPERATION_SECONDS = 240
MAX_STORE_ENTRIES = 10000
ROLES = [f"taira-validator-{index}" for index in range(1, 5)]


def need(ok, reason):
    """Refuse an unproved condition without publishing native diagnostic text."""
    if not ok:
        raise RuntimeError(reason)


def canonical(value):
    """Return the exact public bytes selected for signing and publication."""
    return (json.dumps(value, sort_keys=True, separators=(",", ":")) + "\n").encode()


def digest(raw):
    """Hash public metadata; private/runtime input bytes never enter Python."""
    return hashlib.sha256(raw).hexdigest()


def decode(raw):
    """Reject duplicate/nonfinite JSON before interpreting a public contract."""
    def pairs(rows):
        value = {}
        for key, item in rows:
            need(key not in value, "duplicate public JSON field")
            value[key] = item
        return value
    return json.loads(raw, object_pairs_hook=pairs,
                      parse_constant=lambda _: need(False, "nonfinite public JSON"))


def exact(value, keys, label):
    """Check closed object shape rather than accepting an unknown authority claim."""
    need(isinstance(value, dict) and set(value) == set(keys), label + " fields differ")


def hex_value(value, length, label):
    """Validate a nonzero canonical digest or source identifier."""
    need(isinstance(value, str) and re.fullmatch(f"[0-9a-f]{{{length}}}", value)
         and value != "0" * length, label + " differs")


def direct_path(value):
    """Require a canonical absolute path without shell/control characters."""
    need(isinstance(value, str) and value.startswith("/")
         and os.path.normpath(value) == value
         and not re.search(r"[\x00-\x1f\x7f]", value), "noncanonical path")
    return Path(value)


def reference(value, maximum=MAX_PUBLIC):
    """Validate an exact native-hashed original without following its path."""
    exact(value, ("path", "sha256", "size"), "original")
    direct_path(value["path"])
    hex_value(value["sha256"], 64, "original digest")
    need(type(value["size"]) is int and 0 < value["size"] <= maximum,
         "original byte bound differs")


def source_identity(value):
    """Validate owner-pinned source and public-key descriptors."""
    exact(value, ("repo", "commit", "tree", "signer", "public_key"), "source")
    direct_path(value["repo"])
    for key in ("commit", "tree"):
        hex_value(value[key], 40, "source " + key)
    need(isinstance(value["signer"], str) and re.fullmatch(r"(?:[0-9A-F]{40}|[0-9A-F]{64})", value["signer"]),
         "source signer differs")
    reference(value["public_key"], 64 * 1024)


def validate_plan(plan, *, now_ns=None):
    """Admit only an explicit dev/unqualified, state-preserving first adoption."""
    exact(plan, ("schema", "operation", "provider", "owner_signer", "created_at_ns",
                 "expires_at_ns", "guest_boot_id", "runtime_root", "state_root",
                 "source", "controller", "controller_hashes", "build", "helper",
                 "genesis", "anchor", "checkpoint", "reset_owner", "roles", "release_classification"),
          "adoption plan")
    need(plan["schema"] == PLAN_SCHEMA and plan["provider"] == "macstadium-dublin"
         and re.fullmatch(r"adoption-[0-9a-f]{32}", plan["operation"]), "adoption identity differs")
    need(re.fullmatch(r"(?:[0-9A-F]{40}|[0-9A-F]{64})", plan["owner_signer"]), "owner signer differs")
    need(type(plan["created_at_ns"]) is int and type(plan["expires_at_ns"]) is int
         and 0 < plan["expires_at_ns"] - plan["created_at_ns"] <= 300 * 10**9,
         "adoption authorization interval differs")
    now_ns = time.time_ns() if now_ns is None else now_ns
    need(plan["created_at_ns"] <= now_ns < plan["expires_at_ns"], "adoption plan is not fresh")
    need(re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", plan["guest_boot_id"]),
         "approved guest boot differs")
    need(plan["runtime_root"] == "/srv/taira" and plan["state_root"] == "/var/lib/taira",
         "approved adoption roots differ")
    if plan["reset_owner"] is not None:
        reference(plan["reset_owner"], 65536)
        need(plan["reset_owner"]["path"] == "/var/lib/taira-deployment/.reset-owner.json",
             "retained reset owner path differs")
    need(plan["release_classification"] == {"profile": "dev", "native_release_qualified": False,
          "runtime_update_complete": False, "application_ready": False},
          "adoption cannot promote the installed release")
    source_identity(plan["source"])
    source_identity(plan["controller"])
    exact(plan["controller_hashes"], MODULES, "controller closure")
    for value in plan["controller_hashes"].values():
        hex_value(value, 64, "controller digest")
    exact(plan["build"], ("manifest", "build_record", "target", "version", "wire_schema_hash"), "build")
    reference(plan["build"]["manifest"])
    reference(plan["build"]["build_record"])
    need(plan["build"]["target"] == "aarch64-unknown-linux-gnu"
         and isinstance(plan["build"]["version"], str) and 0 < len(plan["build"]["version"]) < 128,
         "installed target/version differs")
    hex_value(plan["build"]["wire_schema_hash"], 64, "wire schema digest")
    helper = plan["helper"]
    exact(helper, ("binary", "source", "source_path", "source_sha256", "build_record"), "helper")
    reference(helper["binary"], 1024**3)
    source_identity(helper["source"])
    need(helper["source_path"] == "src/bin/taira_finality_verify.rs", "native helper source differs")
    hex_value(helper["source_sha256"], 64, "native helper source digest")
    reference(helper["build_record"])
    genesis = plan["genesis"]
    exact(genesis, ("artifact", "network_id", "chain_id", "public_key", "block_hash",
                    "context_id", "mode", "protocol_version", "validators"), "genesis")
    reference(genesis["artifact"])
    need(re.fullmatch(r"hash:[0-9A-F]{64}#[0-9A-F]{4}", genesis["network_id"])
         and genesis["network_id"][5:69].lower() == genesis["block_hash"], "network/genesis binding differs")
    hex_value(genesis["block_hash"], 64, "genesis block hash")
    hex_value(genesis["context_id"], 64, "genesis context")
    need(isinstance(genesis["chain_id"], str) and len(genesis["chain_id"]) == 36
         and isinstance(genesis["public_key"], str) and 0 < len(genesis["public_key"]) < 256
         and genesis["mode"] in ("permissioned", "npos")
         and type(genesis["protocol_version"]) is int and genesis["protocol_version"] == 1,
         "genesis native expectations differ")
    exact(plan["anchor"], ("height", "context_id"), "anchor")
    need(type(plan["anchor"]["height"]) is int and plan["anchor"]["height"] > 0, "anchor height differs")
    hex_value(plan["anchor"]["context_id"], 64, "anchor context")
    start = 1
    if plan["checkpoint"] is not None:
        exact(plan["checkpoint"], ("artifact", "height", "context_id"), "checkpoint")
        reference(plan["checkpoint"]["artifact"])
        start = plan["checkpoint"]["height"]
        need(type(start) is int and start > 1, "checkpoint height differs")
        hex_value(plan["checkpoint"]["context_id"], 64, "checkpoint context")
    need(start <= plan["anchor"]["height"] <= start + 128, "anchor exceeds native prefix bound")
    rows = plan["roles"]
    need(isinstance(rows, list) and [row.get("role") for row in rows] == ROLES, "four ordered roles required")
    peers, ports = [], []
    for index, row in enumerate(rows):
        exact(row, ("role", "peer_id", "port", "selector", "daemon", "cli", "config", "beacon",
                    "genesis", "unit", "argv", "node_fingerprint", "build_fingerprint", "config_fingerprint"), "role")
        role_root = Path(plan["runtime_root"]) / row["role"]
        exact(row["selector"], ("path", "target"), "selector")
        need(row["selector"]["path"] == str(role_root / "current")
             and row["selector"]["target"] == str(role_root / "releases" / plan["source"]["commit"]),
             "installed role selector differs")
        release = Path(row["selector"]["target"])
        for key, relative in (("daemon", "bin/iroha3d_taira"), ("cli", "bin/iroha"),
                              ("config", "config/config.toml"), ("beacon", "config/beacon.toml")):
            reference(row[key], 1024**3 if key in ("daemon", "cli") else 1024**2)
            need(row[key]["path"] == str(release / relative), "role original path differs")
        reference(row["genesis"])
        need(row["genesis"]["path"] == str(release / "genesis/genesis.json")
             and all(row["genesis"][key] == genesis["artifact"][key] for key in ("sha256", "size")),
             "installed per-role signed genesis differs")
        reference(row["unit"], 64 * 1024)
        need(row["unit"]["path"] == f'/etc/systemd/system/iroha3d-{row["role"]}.service',
             "role unit path differs")
        need(row["argv"] in ([row["daemon"]["path"], "--config", str(role_root / "current/config/config.toml"), "--sora"],
                              [row["daemon"]["path"], "--config", str(role_root / "current/config/beacon.toml"), "--sora"]),
             "approved daemon arguments differ")
        need(type(row["port"]) is int and row["port"] == 8080 + index
             and isinstance(row["peer_id"], str) and re.fullmatch(r"ea0130[0-9A-F]{96}", row["peer_id"]),
             "role loopback or canonical BLS identity differs")
        for key in ("node_fingerprint", "build_fingerprint", "config_fingerprint"):
            hex_value(row[key], 64, "role " + key)
        peers.append(row["peer_id"])
        ports.append(row["port"])
    need(len(set(peers)) == len(set(ports)) == 4
         and genesis["validators"] == sorted(peers), "independently pinned four-peer roster differs")
    return plan


@contextlib.contextmanager
def held(ref, *, private=False, hash_bytes=True):
    """Seal an exact descriptor; native sha256sum alone receives private bytes."""
    reference(ref, 1024**2 if private else 1024**3)
    path = direct_path(ref["path"])
    fd = observation._open_direct(path)
    try:
        before = os.fstat(fd)
        need(stat.S_ISREG(before.st_mode) and before.st_uid == os.geteuid()
             and before.st_nlink == 1 and not before.st_mode & 0o022
             and before.st_size == ref["size"]
             and (not private or stat.S_IMODE(before.st_mode) == 0o600), "original custody differs")
        if hash_bytes:
            tool = source._tool("sha256sum" if sys.platform == "linux" else "shasum")
            args = [tool] if sys.platform == "linux" else [tool, "-a", "256"]
            result = subprocess.run(args, stdin=fd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                    timeout=30, env={"PATH": "/usr/bin:/bin", "LC_ALL": "C"})
            need(result.returncode == 0 and result.stdout == (ref["sha256"] + "  -\n").encode(),
                 "native original digest differs")
            os.lseek(fd, 0, os.SEEK_SET)
        need(observation._stamp(before) == observation._stamp(os.fstat(fd))
             == observation._stamp(os.lstat(path)), "original changed during admission")
        yield fd
        need(observation._stamp(before) == observation._stamp(os.fstat(fd))
             == observation._stamp(os.lstat(path)), "held original changed")
    finally:
        os.close(fd)


def public_bytes(ref, maximum=MAX_PUBLIC):
    """Read only explicitly public originals through a digest-admitted FD."""
    reference(ref, maximum)
    with held(ref) as fd:
        raw = os.read(fd, ref["size"] + 1)
        need(len(raw) == ref["size"], "public original size differs")
        return raw


def unpinned_public(path, maximum=MAX_PUBLIC):
    """Read a caller-selected public control before its external authentication."""
    path = direct_path(str(path))
    fd = observation._open_direct(path)
    try:
        before = os.fstat(fd)
        need(stat.S_ISREG(before.st_mode) and before.st_uid == os.geteuid()
             and before.st_nlink == 1 and stat.S_IMODE(before.st_mode) == 0o600
             and 0 < before.st_size <= maximum, "public control custody differs")
        raw = os.read(fd, maximum + 1)
        need(len(raw) == before.st_size and observation._stamp(before)
             == observation._stamp(os.fstat(fd)) == observation._stamp(os.lstat(path)),
             "public control changed during read")
        return raw
    finally:
        os.close(fd)


def owner_authorization(plan_raw, signature_raw, key_raw, fingerprint):
    """Verify a detached exact-plan signature in an isolated public-only keyring."""
    need(re.fullmatch(r"(?:[0-9A-F]{40}|[0-9A-F]{64})", fingerprint), "external owner fingerprint differs")
    source._public_key_packet_check(key_raw)
    with tempfile.TemporaryDirectory(prefix=".taira-adoption-pub-", dir="/tmp") as name:
        root = Path(name)
        env = source._environment()
        env["GNUPGHOME"] = str(root)
        program = source._tool("gpg")
        source._run([program, "--batch", "--no-options", "--no-autostart", "--no-auto-key-retrieve", "--import"],
                    cwd=root, payload=key_raw, maximum=64 * 1024, env=env)
        (root / "plan.json").write_bytes(plan_raw)
        (root / "plan.sig").write_bytes(signature_raw)
        status = source._run([program, "--batch", "--no-options", "--no-autostart",
                              "--no-auto-key-retrieve", "--status-fd", "1", "--verify",
                              str(root / "plan.sig"), str(root / "plan.json")],
                             cwd=root, maximum=64 * 1024, env=env)
        valid = [line.split() for line in status.decode("ascii").splitlines()
                 if line.startswith("[GNUPG:] VALIDSIG ")]
        need(len(valid) == 1 and valid[0][2] == fingerprint, "plan signature owner differs")
    return {"plan_sha256": digest(plan_raw), "signature_sha256": digest(signature_raw),
            "owner_key_sha256": digest(key_raw), "owner_signer": fingerprint,
            "exact_plan_signature_verified": True}


def verify_source(value):
    """Use maintained native Git/GPG verification against owner-approved public keys."""
    source_identity(value)
    key = public_bytes(value["public_key"], 64 * 1024)
    root = direct_path(value["repo"])
    source._verify_signature(root, value["commit"], value["signer"], key)
    tree = source._git(root, "rev-parse", value["commit"] + "^{tree}").decode().strip()
    need(tree == value["tree"], "signed source tree differs")
    return {"commit": value["commit"], "tree": tree, "signer": value["signer"],
            "signature_verified": True}


def inspect_inputs(plan, authorization):
    """Authenticate public build/source closure without reading private files or nodes."""
    need(plan["owner_signer"] == authorization["owner_signer"], "external plan owner differs")
    sources = {key: verify_source(plan[key]) for key in ("source", "controller")}
    for name, expected in plan["controller_hashes"].items():
        raw = source._git(Path(plan["controller"]["repo"]), "show", plan["controller"]["commit"] + ":scripts/" + name)
        need(digest(raw) == expected == digest(LOADED_SOURCE[name]) == digest((HERE / name).read_bytes()),
             "signed executed controller source differs")
    sources["helper"] = verify_source(plan["helper"]["source"])
    helper = plan["helper"]
    raw = source._git(Path(helper["source"]["repo"]), "show",
                      helper["source"]["commit"] + ":" + helper["source_path"])
    need(digest(raw) == helper["source_sha256"], "signed native helper source differs")
    with held(helper["binary"]):
        pass
    helper_build = decode(public_bytes(helper["build_record"]))
    exact(helper_build, ("schema", "source_commit", "source_tree", "target", "build_exit_code",
                         "artifact_sha256", "artifact_size", "command_receipt", "native_release_qualified"),
          "native helper build")
    need(helper_build["schema"] == "taira.adoption-helper-build.v1"
         and helper_build["source_commit"] == helper["source"]["commit"]
         and helper_build["source_tree"] == helper["source"]["tree"]
         and helper_build["target"] == plan["build"]["target"]
         and helper_build["build_exit_code"] == 0
         and helper_build["artifact_sha256"] == helper["binary"]["sha256"]
         and helper_build["artifact_size"] == helper["binary"]["size"]
         and helper_build["native_release_qualified"] is False, "native helper build provenance differs")
    command_result = decode(public_bytes(helper_build["command_receipt"]))
    need(command_result.get("exit_code") == 0, "native helper build command failed")
    manifest = decode(public_bytes(plan["build"]["manifest"]))
    public_bytes(plan["build"]["build_record"])
    need(manifest.get("schema") == "owner-private.exact-carrier-artifacts.v1"
         and manifest.get("source_commit") == plan["source"]["commit"]
         and manifest.get("source_tree") == plan["source"]["tree"]
         and manifest.get("profile") == "dev" and manifest.get("build_exit_code") == 0
         and manifest.get("build_result_sha256") == plan["build"]["build_record"]["sha256"]
         and manifest.get("native_release_qualification_claimed") is False, "installed dev build differs")
    for role in plan["roles"]:
        for field, name in (("daemon", "iroha3d_taira"), ("cli", "iroha")):
            rows = [row for row in manifest.get("artifacts", []) if row.get("name") == name]
            need(len(rows) == 1 and all(rows[0].get(key) == role[field][key] for key in ("size", "sha256")),
                 "installed bytes differ from exact-source build")
    with held(plan["genesis"]["artifact"]):
        pass
    if plan["checkpoint"] is not None:
        with held(plan["checkpoint"]["artifact"]):
            pass
    return {"schema": "taira.ledger-adoption.inspection.v1", "authorization": authorization,
            "sources": sources, "public_inputs_verified": True, "host_contacted": False,
            "native_release_qualified": False, "runtime_update_complete": False}


def metadata_tree(root):
    """Capture bounded ledger/safety metadata only; never open their file bodies."""
    root = direct_path(str(root))
    paths = [root]
    result = []
    while paths:
        path = paths.pop()
        info = path.lstat()
        need(info.st_uid == info.st_gid == 0 and not info.st_mode & 0o022
             and (stat.S_ISDIR(info.st_mode) or stat.S_ISREG(info.st_mode)), "retained store custody differs")
        need(path.resolve() == path and (stat.S_ISDIR(info.st_mode) or info.st_nlink == 1),
             "retained store alias differs")
        result.append({"path": str(path), "stamp": list(observation._stamp(info))})
        need(len(result) + len(paths) <= MAX_STORE_ENTRIES, "retained store metadata exceeds bound")
        if stat.S_ISDIR(info.st_mode):
            paths.extend(sorted(path.iterdir(), reverse=True))
    return sorted(result, key=lambda row: row["path"])


def native_process_argv(pid, argv):
    """Compare public expected argv through a pipe; native cmp reads procfs.

    Procfs cmdline has a reported regular-file size of zero. A regular stdin
    file lets GNU cmp reject unequal stat sizes before comparing actual bytes.
    A pipe forces the exact native byte comparison without reading procfs into
    Python or exposing unexpected process argument bytes.
    """
    checked = subprocess.run(["/usr/bin/cmp", "-s", "-", f"/proc/{pid}/cmdline"],
                             input=("\0".join(argv) + "\0").encode(),
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             timeout=5, env=guest.ENV)
    need(checked.returncode == 0, "installed process arguments differ")


def capture_role(plan, row, *, rehash=True):
    """Bind process, selectors, native-hashed config and retained store metadata."""
    unit = f'iroha3d-{row["role"]}.service'
    process = guest.systemd(unit)
    need(process["ActiveState"] == "active" and process["SubState"] == "running"
         and process["ControlPID"] == "0" and int(process["MainPID"]) > 0, "installed validator is not active")
    pid = process["MainPID"]
    need(os.readlink(f"/proc/{pid}/exe") == row["daemon"]["path"], "installed executable differs")
    selector = Path(row["selector"]["path"])
    selector_info = selector.lstat()
    need(stat.S_ISLNK(selector_info.st_mode) and selector_info.st_uid == selector_info.st_gid == 0
         and os.readlink(selector) == row["selector"]["target"], "installed selector changed")
    native_process_argv(pid, row["argv"])
    files = {}
    for field in ("daemon", "cli", "config", "beacon", "genesis", "unit"):
        with held(row[field], private=field in ("config", "beacon"), hash_bytes=rehash) as fd:
            files[field] = list(observation._stamp(os.fstat(fd)))
    state = metadata_tree(Path(plan["state_root"]) / row["role"])
    need(guest.systemd(unit) == process, "installed process changed during capture")
    return {"role": row["role"], "systemd": process, "selector_stamp": list(observation._stamp(selector_info)),
            "selector_target": row["selector"]["target"], "files": files, "store": state}


class BoundNode:
    """A direct loopback observer whose GETs revalidate every retained identity."""
    def __init__(self, plan, row, captured):
        self.plan, self.row, self.captured = plan, row, captured
        self.port = row["port"]

    def assert_identity(self):
        need(capture_role(self.plan, self.row, rehash=False) == self.captured, "adoption identity/store changed")


def helper_expectations(plan, row, challenge, height):
    """Map externally authorized pins into the maintained native v3 contract."""
    genesis, checkpoint = plan["genesis"], plan["checkpoint"]
    return {"schema": "bpng.taira-finality-expectations.v3", "expectedNetworkId": genesis["network_id"],
            "chainId": genesis["chain_id"], "signedGenesisSha256": genesis["artifact"]["sha256"],
            "genesisPublicKey": genesis["public_key"], "consensusMode": genesis["mode"],
            "consensusProtocolVersion": genesis["protocol_version"],
            "checkpointSha256": checkpoint["artifact"]["sha256"] if checkpoint else None,
            "checkpointHeight": checkpoint["height"] if checkpoint else None,
            "checkpointContextId": checkpoint["context_id"] if checkpoint else None,
            "genesisBlockHash": genesis["block_hash"], "genesisContextId": genesis["context_id"],
            "anchorHeight": plan["anchor"]["height"], "anchorContextId": plan["anchor"]["context_id"],
            "maxSuccessors": 128, "nodePeerId": row["peer_id"], "nodeFingerprint": row["node_fingerprint"],
            "buildFingerprint": row["build_fingerprint"], "configFingerprint": row["config_fingerprint"],
            "challenge": challenge, "observedTipHeight": height, "expectedTipMode": genesis["mode"],
            "expectedSourceCommit": plan["source"]["commit"], "genesisValidators": genesis["validators"],
            "tipValidators": genesis["validators"]}


def validate_native_receipt(receipt, expected, refs):
    """Preserve helper limitations and bind its verified output to actual inputs."""
    need(receipt.get("schema") == "bpng.taira-finality-verification.v3"
         and all(receipt.get(key) == ref["sha256"] for key, ref in refs.items()), "native finality input binding differs")
    for key in ("nodeSignatureVerified", "genesisProofVerified", "tipProofVerified",
                "tipCertificateVerified", "anchorToTipChainVerified", "selectedRootToTipChainVerified"):
        need(receipt.get(key) is True, "native finality verification incomplete")
    for key in ("expectationsAuthorityAuthenticated", "sourceCommitBinaryMappingAuthenticated", "mutationAuthorized"):
        need(receipt.get(key) is False, "native helper authority was relabeled")
    pairs = {"expectedSourceCommit": "expectedSourceCommit", "networkId": "expectedNetworkId",
             "challenge": "challenge", "nodePeerId": "nodePeerId", "nodeFingerprint": "nodeFingerprint",
             "buildFingerprint": "buildFingerprint", "configFingerprint": "configFingerprint",
             "anchorHeight": "anchorHeight", "anchorContextId": "anchorContextId",
             "checkpointSha256": "checkpointSha256", "checkpointHeight": "checkpointHeight",
             "checkpointContextId": "checkpointContextId"}
    need(all(receipt.get(key) == expected[value] for key, value in pairs.items()), "native finality expectations differ")
    need(receipt.get("statusCommittedHeight") == receipt.get("statusAppliedHeight") == expected["observedTipHeight"]
         and all(receipt.get(key) is False for key in ("statusUnanchored", "statusAbstaining"))
         and receipt.get("statusHalted") is None
         and receipt.get("tip", {}).get("height") == expected["observedTipHeight"]
         and receipt.get("tip", {}).get("validators") == expected["tipValidators"], "native live-tip status differs")
    hex_value(receipt["tip"].get("blockHash"), 64, "native tip block hash")
    return receipt


def publish(path, value):
    """Durably publish create-new public evidence and return its original reference."""
    raw = canonical(value)
    guest.write_new(path, raw)
    return {"path": str(path), "sha256": digest(raw), "size": len(raw)}


def publish_original(path, raw, maximum):
    """Retain actual native HTTP body bytes without JSON/signature reconstruction."""
    need(isinstance(raw, bytes) and 0 < len(raw) <= maximum, "native public original exceeds bound")
    guest.write_new(path, raw)
    return {"path": str(path), "sha256": digest(raw), "size": len(raw)}


def verify_peer(plan, row, captured, directory, challenge, deadline):
    """Generate fresh local evidence and execute the actual pinned native helper."""
    node = BoundNode(plan, row, captured)
    status, status_raw = observation.get_public_original(node, "/status", {}, deadline)
    status_ref = publish_original(directory / "status.json", status_raw, 1024**2)
    build = status.get("build", {})
    height = status.get("blocks")
    need(build.get("git_commit_sha") == plan["source"]["commit"]
         and build.get("target_triple") == plan["build"]["target"]
         and build.get("version") == plan["build"]["version"]
         and build.get("wire_schema_hash") == plan["build"]["wire_schema_hash"]
         and type(height) is int and height >= plan["anchor"]["height"] and status.get("peers") == 3,
         "fresh installed status/build differs")
    start = plan["checkpoint"]["height"] if plan["checkpoint"] else 1
    need(1 < height <= start + 128, "native proof prefix exceeds admitted bound")
    _, attestation_raw = observation.get_public_original(node, f"/v1/bridge/finality/attestation/{height}",
                                    {"x-iroha-finality-challenge": challenge}, deadline, maximum=8*1024**2)
    proof_refs, proof_raw = [], []
    for index in range(start, height + 1):
        _, raw = observation.get_public_original(node, f"/v1/bridge/finality/{index}", {}, deadline,
                                                 maximum=8*1024**2)
        proof_refs.append(publish_original(directory / f"proof-{index}.json", raw, 8*1024**2))
        proof_raw.append(raw)
        need(sum(map(len, proof_raw)) <= 64 * 1024**2 - 1024, "native proof prefix exceeds byte bound")
    # Each member is an already validated, original native JSON slice. Preserve
    # every slice; only the new proof-vector envelope belongs to this collector.
    prefix_raw = b'{"schema":"bpng.taira-finality-prefix.v2","proofs":[' + b','.join(proof_raw) + b']}\n'
    expectations = helper_expectations(plan, row, challenge, height)
    refs = {"expectationsSha256": publish(directory / "expectations.json", expectations),
            "attestationSha256": publish_original(directory / "attestation.json", attestation_raw, 8*1024**2),
            "proofChainSha256": publish_original(directory / "proof-chain.json", prefix_raw, 64*1024**2),
            "signedGenesisSha256": plan["genesis"]["artifact"]}
    with contextlib.ExitStack() as stack:
        binary = stack.enter_context(held(plan["helper"]["binary"]))
        args, fds = [], [binary]
        for flag, key in (("--expectations", "expectationsSha256"), ("--attestation", "attestationSha256"),
                          ("--proof-chain", "proofChainSha256"), ("--signed-genesis", "signedGenesisSha256")):
            fd = stack.enter_context(held(refs[key]))
            args += [flag, f"fd:{fd}"]
            fds.append(fd)
        if plan["checkpoint"]:
            fd = stack.enter_context(held(plan["checkpoint"]["artifact"]))
            args += ["--checkpoint", f"fd:{fd}"]
            fds.append(fd)
        executable = f"/proc/self/fd/{binary}"
        stdout = os.open(directory / "native-verification.json", os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        stderr = os.open(directory / "native-verification.stderr", os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        try:
            result = subprocess.run([executable, *args], stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr,
                                    pass_fds=tuple(fds), env=guest.ENV, timeout=max(1, min(30, deadline-time.monotonic())))
            os.fsync(stdout)
            os.fsync(stderr)
        finally:
            os.close(stdout)
            os.close(stderr)
        need(result.returncode == 0, "native finality helper rejected current evidence")
    raw = unpinned_public(directory / "native-verification.json")
    receipt = validate_native_receipt(decode(raw), expectations, refs)
    node.assert_identity()
    need(guest.native_kura_hash(row["role"], height) == receipt["tip"]["blockHash"],
         "native verified tip differs from retained canonical Kura prefix")
    return {"role": row["role"], "height": height, "tip_hash": receipt["tip"]["blockHash"],
            "context_id": receipt["tip"]["contextId"], "originals": refs,
            "status_original": status_ref, "proof_originals": proof_refs,
            "native_verification": {"path": str(directory / "native-verification.json"),
                                    "sha256": digest(raw), "size": len(raw)}}


def validate_invariance(before, after, peers):
    """Require exact untouched metadata and a shared, natively verified anchor tip."""
    need([row["role"] for row in before] == [row["role"] for row in after]
         == [row["role"] for row in peers] == ROLES, "adoption observations lack exact cohort")
    need(before == after, "process/selector/config/genesis/store invariance failed")
    need(len({(row["height"], row["tip_hash"], row["context_id"]) for row in peers}) == 1,
         "four native verified ledger tips differ")


def apply(plan, authorization, inspection, originals):
    """Publish a genuine new current-state baseline; never mutate validator state."""
    validate_plan(plan)
    need(os.geteuid() == 0 and sys.platform == "linux" and platform.machine() in ("aarch64", "arm64"),
         "adoption apply requires approved AArch64 Linux root")
    need(Path("/proc/sys/kernel/random/boot_id").read_text().strip() == plan["guest_boot_id"],
         "approved guest boot changed")
    need(inspection["authorization"] == authorization and inspection["public_inputs_verified"] is True,
         "authenticated adoption inspection differs")
    need(originals["plan"] == canonical(plan)
         and digest(originals["plan"]) == authorization["plan_sha256"]
         and digest(originals["signature"]) == authorization["signature_sha256"]
         and digest(originals["key"]) == authorization["owner_key_sha256"],
         "authenticated original authorization bytes differ")
    guest.STATE_ROOT, guest.ROLES, guest.PORTS = Path(plan["state_root"]), tuple(ROLES), tuple(row["port"] for row in plan["roles"])
    deadline = time.monotonic() + MAX_OPERATION_SECONDS
    with guest.deployment_locks({"deployment": {"runtime_root": plan["runtime_root"]}},
                                read_only_observation=True, observation_owner=plan["reset_owner"]) as lease:
        validate_plan(plan)
        directory = Path(plan["runtime_root"]) / plan["operation"]
        need(not os.path.lexists(directory), "adoption operation exists; never replay")
        directory.mkdir(mode=0o700)
        guest.sync(directory.parent)
        guest.ATTEMPT = directory
        plan_original = publish(directory / "intent.json", plan)
        guest.write_new(directory / "intent.sig", originals["signature"])
        guest.write_new(directory / "owner-public-key.gpg", originals["key"])
        authorization_originals = {"plan": plan_original,
            "signature": {"path": str(directory / "intent.sig"), "sha256": digest(originals["signature"]),
                          "size": len(originals["signature"])},
            "owner_public_key": {"path": str(directory / "owner-public-key.gpg"), "sha256": digest(originals["key"]),
                                 "size": len(originals["key"])}}
        publish(directory / "authorization.json", authorization)
        publish(directory / "inspection.json", inspection)
        # Keep all selected originals sealed through observation. Repeated GET
        # rechecks use stamps; full native hashing is done at these two barriers.
        with contextlib.ExitStack() as retained:
            genesis_fd = retained.enter_context(held(plan["genesis"]["artifact"]))
            genesis_before = list(observation._stamp(os.fstat(genesis_fd)))
            for row in plan["roles"]:
                for field in ("daemon", "cli", "config", "beacon", "genesis", "unit"):
                    retained.enter_context(held(row[field], private=field in ("config", "beacon")))
            before = [capture_role(plan, row, rehash=False) for row in plan["roles"]]
            publish(directory / "observed-before.json", before)
            peers, challenges = [], set()
            for index, (row, captured) in enumerate(zip(plan["roles"], before, strict=True)):
                peer_directory = directory / row["role"]
                peer_directory.mkdir(mode=0o700)
                challenge = secrets.token_hex(32)
                need(challenge != "0" * 64 and challenge not in challenges, "fresh distinct challenge generation failed")
                challenges.add(challenge)
                # Native diagnostics go directly to private files, never through Python.
                guest.native_private_command([row["daemon"]["path"], "--config", row["argv"][2],
                                               "--sora", "--check-config"], timeout=30, name=f"check-config-{index+1}")
                guest.public_probe(index, "/readyz")
                peers.append(verify_peer(plan, row, captured, peer_directory, challenge, deadline))
                guest.public_probe(index, "/readyz")
            after = [capture_role(plan, row) for row in plan["roles"]]
            with held(plan["genesis"]["artifact"]) as fd:
                need(genesis_before == list(observation._stamp(os.fstat(fd))), "signed genesis metadata changed")
            validate_invariance(before, after, peers)
            need(time.monotonic() < deadline, "adoption observation deadline exceeded")
            validate_plan(plan)
            publish(directory / "observed-after.json", after)
            baseline = {"schema": BASELINE_SCHEMA, "operation": plan["operation"],
                    "commit": plan["source"]["commit"], "network_id": plan["genesis"]["network_id"],
                    "authorization": authorization, "authorization_originals": authorization_originals,
                    "inspection": inspection, "peers": peers,
                    "before": before, "after": after, "release_classification": plan["release_classification"],
                    "signed_genesis_stamp": genesis_before,
                    "current_state_invariance_verified": True, "baseline_published": True,
                    "native_release_qualified": False, "runtime_update_complete": False,
                    "historical_stop_or_restore_claimed": False, "application_ready": False,
                    "read_only_observation": True, "reset_owner_preserved": True,
                    "observation_lease": lease,
                    "validator_state_mutated": False, "transaction_submitted": False,
                    "published_at_ns": time.time_ns()}
        # Recheck the read-only owner lease before publishing completion. The
        # context repeats this check on exit without claiming update authority.
        if lease['reset_owner_reference'] is not None:
            with held(lease['reset_owner_reference'], private=True) as fd:
                info = os.fstat(fd)
                stamp = [info.st_dev, info.st_ino, info.st_mode, info.st_uid, info.st_gid,
                         info.st_nlink, info.st_size, info.st_mtime_ns, info.st_ctime_ns]
                need(stamp == lease['reset_owner_stamp'], 'retained reset owner changed before publication')
        else:
            need(not os.path.lexists(guest.DEPLOYMENT_STATE_ROOT / '.reset-owner.json'),
                 'reset owner appeared before observation publication')
        # All held-original rechecks have succeeded before the baseline exists.
        validate_plan(plan)
        return publish(directory / "baseline.json", baseline)


def main():
    """Expose separate local planning, public inspection and explicit guest apply."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("plan-only", "inspect", "apply"))
    parser.add_argument("--plan", type=Path, required=True)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--signature", type=Path)
    parser.add_argument("--owner-key", type=Path)
    parser.add_argument("--owner-fingerprint")
    args = parser.parse_args()
    os.umask(0o077)
    raw = unpinned_public(args.plan)
    plan = validate_plan(decode(raw))
    if args.action == "plan-only":
        need(args.output is not None and args.signature is None and args.owner_key is None
             and args.owner_fingerprint is None, "plan-only accepts no execution authorization")
        path = direct_path(str(args.output))
        need(path.parent.resolve() == path.parent and stat.S_IMODE(path.parent.stat().st_mode) == 0o700
             and path.parent.stat().st_uid == os.geteuid(), "private planning output directory required")
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        with os.fdopen(fd, "wb") as out:
            out.write(canonical(plan))
            out.flush()
            os.fsync(out.fileno())
        print(json.dumps({"plan": str(path), "plan_sha256": digest(canonical(plan)), "host_contacted": False}))
        return
    need(args.output is None and args.signature is not None and args.owner_key is not None
         and args.owner_fingerprint is not None, "inspect/apply require external exact-plan authorization")
    need(raw == canonical(plan), "only exact canonical plan bytes can be authorized")
    originals = {"plan": raw, "signature": unpinned_public(args.signature, 64 * 1024),
                 "key": unpinned_public(args.owner_key, 64 * 1024)}
    authorization = owner_authorization(raw, originals["signature"], originals["key"], args.owner_fingerprint)
    inspection = inspect_inputs(plan, authorization)
    result = inspection if args.action == "inspect" else apply(plan, authorization, inspection, originals)
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
