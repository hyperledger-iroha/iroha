#!/usr/bin/env python3
"""Closed, data-only contracts for the pending Linux isolation backend.

This module does not launch a process, inspect a host, accept a provision, or
authorize execution.  It reserves exact version-one shapes so a later review
can discuss bootstrap, rootfs, mount, namespace, Landlock, seccomp, descriptor,
and descendant evidence without treating self-asserted JSON as kernel proof.

TODO: A separately reviewed successor may make these records authoritative
only after a provisioned static helper and the mandatory Linux integration
suite exist.  Version one remains unconditionally blocked.
"""

from __future__ import annotations

import copy
import json
from pathlib import PurePosixPath
import re
from typing import Any, Dict, Mapping, Sequence


KERNEL_BLOCKER = "profile_evidence.kernel_write_isolation_unavailable"
QUALIFICATION_SCHEMA = "iroha.linux-isolation.qualification.v1"
PROVISION_SCHEMA = "iroha.linux-isolation.provision.v1"
REQUEST_SCHEMA = "iroha.linux-isolation.request.v1"
ENTRY_SCHEMA = "iroha.linux-isolation.entry.v1"
TERMINAL_SCHEMA = "iroha.linux-isolation.terminal.v1"
EXECUTION_SEAL_SCHEMA = "iroha.linux-isolation.execution-seal.v1"
SCHEMA_VERSION = 1
MAX_RECORD_BYTES = 1024 * 1024
MAX_SIGNED_64 = (1 << 63) - 1
MAX_PATH_BYTES = 4095

SHA256 = re.compile(r"[0-9a-f]{64}\Z")
COMMIT = re.compile(r"[0-9a-f]{40}\Z")
SIGNED_64 = re.compile(r"(?:0|[1-9][0-9]{0,18})\Z")
IDENTIFIER = re.compile(r"[a-z0-9][a-z0-9._:-]{0,127}\Z")
REVIEWER = re.compile(r"[!-~]{1,256}\Z")
KERNEL_RELEASE = re.compile(r"[A-Za-z0-9][A-Za-z0-9._+-]{0,127}\Z")
UID_MAP = re.compile(r"0 [1-9][0-9]* 1\Z")

EXECUTION_ROLES = (
    "nightly-fuzz",
    "nexus-cross-dataspace",
    "nexus-cross-lane",
    "paired-profiles",
    "sumeragi-formal",
)
ROLE_NETWORK_MODES = {
    "nightly-fuzz": "offline",
    "nexus-cross-dataspace": "loopback",
    "nexus-cross-lane": "loopback",
    "paired-profiles": "offline",
    "sumeragi-formal": "offline",
}
ROLE_SOURCE_ROLES = {
    "nightly-fuzz": ("source-a",),
    "nexus-cross-dataspace": ("source-a",),
    "nexus-cross-lane": ("source-a",),
    "paired-profiles": ("source-a", "source-b"),
    "sumeragi-formal": ("source-a",),
}
NETWORK_MODES = ("loopback", "offline")
PROFILES = ("loopback-build-v1", "offline-build-v1")
ARCHITECTURES = {"x86_64": "0xc000003e"}
NAMESPACES = ("ipc", "mount", "network", "pid", "user", "uts")
ACTIVITY_FIELDS = (
    "cargo_started",
    "helper_started",
    "network_started",
    "process_started",
    "rustc_started",
    "target_created",
    "tools_resolved",
    "workload_started",
)
INPUT_KINDS = frozenset(
    {
        "bundle",
        "cache-tree",
        "cargo-lock",
        "control-manifest",
        "policy",
        "rootfs-manifest",
        "source-manifest",
        "toolchain-tree",
    }
)
REQUIRED_INPUT_KINDS = frozenset(
    {"control-manifest", "policy", "rootfs-manifest", "source-manifest", "toolchain-tree"}
)

FD_POLICIES: Dict[str, Dict[str, Any]] = {
    "rootfs": {"fd": 3, "access": "opath-readonly"},
    "source-a": {"fd": 4, "access": "opath-readonly"},
    "source-b": {"fd": 5, "access": "opath-readonly"},
    "control": {"fd": 6, "access": "opath-readonly"},
    "toolchain": {"fd": 7, "access": "opath-readonly"},
    "cache-seed": {"fd": 8, "access": "opath-readonly"},
    "state": {"fd": 9, "access": "opath-readwrite"},
    "target": {"fd": 10, "access": "opath-readwrite"},
    "evidence": {"fd": 11, "access": "opath-readwrite"},
    "receipt": {"fd": 12, "access": "write-only-result"},
    "request": {"fd": 13, "access": "read-only"},
}

# The order is part of the request encoding.  Every writable mount is explicit;
# a later helper may not accept a caller-selected target path or access mode.
MOUNT_POLICIES: Dict[str, Dict[str, Any]] = {
    "rootfs": {
        "target": "/",
        "filesystem": "bind",
        "source_fd": 3,
        "writable": False,
        "executable": True,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "source-a": {
        "target": "/inputs/source-a",
        "filesystem": "bind",
        "source_fd": 4,
        "writable": False,
        "executable": True,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "source-b": {
        "target": "/inputs/source-b",
        "filesystem": "bind",
        "source_fd": 5,
        "writable": False,
        "executable": True,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "control": {
        "target": "/inputs/control",
        "filesystem": "bind",
        "source_fd": 6,
        "writable": False,
        "executable": False,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "toolchain": {
        "target": "/inputs/toolchain",
        "filesystem": "bind",
        "source_fd": 7,
        "writable": False,
        "executable": True,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "cache-seed": {
        "target": "/inputs/cache-seed",
        "filesystem": "bind",
        "source_fd": 8,
        "writable": False,
        "executable": False,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "state": {
        "target": "/work/state",
        "filesystem": "bind",
        "source_fd": 9,
        "writable": True,
        "executable": False,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "target": {
        "target": "/work/target",
        "filesystem": "bind",
        "source_fd": 10,
        "writable": True,
        "executable": True,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "evidence": {
        "target": "/work/evidence",
        "filesystem": "bind",
        "source_fd": 11,
        "writable": True,
        "executable": False,
        "recursive": True,
        "nosuid": True,
        "nodev": True,
    },
    "home": {
        "target": "/home/runner",
        "filesystem": "tmpfs",
        "source_fd": None,
        "writable": True,
        "executable": False,
        "recursive": False,
        "nosuid": True,
        "nodev": True,
    },
    "tmp": {
        "target": "/tmp",
        "filesystem": "tmpfs",
        "source_fd": None,
        "writable": True,
        "executable": False,
        "recursive": False,
        "nosuid": True,
        "nodev": True,
    },
    "run": {
        "target": "/run",
        "filesystem": "tmpfs",
        "source_fd": None,
        "writable": True,
        "executable": False,
        "recursive": False,
        "nosuid": True,
        "nodev": True,
    },
    "dev-shm": {
        "target": "/dev/shm",
        "filesystem": "tmpfs",
        "source_fd": None,
        "writable": True,
        "executable": False,
        "recursive": False,
        "nosuid": True,
        "nodev": True,
    },
    "proc": {
        "target": "/proc",
        "filesystem": "proc",
        "source_fd": None,
        "writable": False,
        "executable": False,
        "recursive": False,
        "nosuid": True,
        "nodev": True,
    },
}

LANDLOCK_FS_ACCESS = (
    "execute",
    "ioctl-dev",
    "make-block",
    "make-char",
    "make-dir",
    "make-fifo",
    "make-reg",
    "make-sock",
    "make-sym",
    "read-dir",
    "read-file",
    "refer",
    "remove-dir",
    "remove-file",
    "truncate",
    "write-file",
)
LANDLOCK_NET_ACCESS = ("bind-tcp", "connect-tcp")
LANDLOCK_SCOPES = ("abstract-unix-socket", "signal")


PENDING_QUALIFICATION: Dict[str, Any] = {
    "bootstrap": {
        "artifact_id": None,
        "build_command_sha256": None,
        "builder_image_digest": None,
        "compiler_tree_sha256": None,
        "provenance_sha256": None,
        "source_commit": None,
        "source_sha256": None,
    },
    "helper": {
        "artifact_id": None,
        "bytes": None,
        "dt_needed": None,
        "elf_machine": None,
        "pt_interp": None,
        "sha256": None,
        "source_sha256": None,
        "static": None,
        "writable_executable_segments": None,
    },
    "integration": {
        "artifact_id": None,
        "architecture": None,
        "kernel_release": None,
        "landlock_abi": None,
        "passed": None,
        "suite_sha256": None,
    },
    "policy": {
        "landlock_abi_maximum": None,
        "landlock_abi_minimum": None,
        "profiles": None,
        "seccomp_bpf_sha256": None,
        "source_sha256": None,
    },
    "qualification": "pending",
    "reason": KERNEL_BLOCKER,
    "review": {
        "artifact_id": None,
        "reviewed_by": None,
        "signer_fingerprint": None,
    },
    "rootfs": {
        "artifact_id": None,
        "manifest_bytes": None,
        "manifest_records": None,
        "manifest_sha256": None,
        "platform": None,
        "readonly_provisioning": None,
        "tree_sha256": None,
    },
    "schema": QUALIFICATION_SCHEMA,
    "schema_version": SCHEMA_VERSION,
}


class KernelIsolationUnavailable(ValueError):
    """The reserved version-one records cannot authorize execution."""


def _unavailable() -> None:
    raise KernelIsolationUnavailable(KERNEL_BLOCKER)


def _json_equal(left: Any, right: Any) -> bool:
    try:
        return json.dumps(
            left, sort_keys=True, separators=(",", ":"), allow_nan=False
        ) == json.dumps(right, sort_keys=True, separators=(",", ":"), allow_nan=False)
    except (RecursionError, TypeError, ValueError) as error:
        raise ValueError("Linux isolation record is not canonicalizable") from error


def canonical_json_bytes(document: Mapping[str, Any]) -> bytes:
    """Return the one bounded compact representation used for digest binding."""

    try:
        payload = (
            json.dumps(
                document,
                sort_keys=True,
                separators=(",", ":"),
                allow_nan=False,
            )
            + "\n"
        ).encode("utf-8")
    except (RecursionError, TypeError, ValueError) as error:
        raise ValueError("Linux isolation record is not canonicalizable") from error
    if not 0 < len(payload) <= MAX_RECORD_BYTES:
        raise ValueError("Linux isolation record exceeds its byte limit")
    return payload


def strict_json(payload: bytes, *, label: str) -> Dict[str, Any]:
    """Decode bounded JSON while rejecting duplicate keys and non-finite values."""

    if type(payload) is not bytes or not 0 < len(payload) <= MAX_RECORD_BYTES:
        raise ValueError(label + " must be one bounded JSON record")

    def pairs(rows: Sequence[tuple[str, Any]]) -> Dict[str, Any]:
        result: Dict[str, Any] = {}
        for key, value in rows:
            if key in result:
                raise ValueError("duplicate JSON field: " + key)
            result[key] = value
        return result

    def constant(value: str) -> None:
        raise ValueError("non-finite JSON value: " + value)

    try:
        value = json.loads(
            payload.decode("utf-8", errors="strict"),
            object_pairs_hook=pairs,
            parse_constant=constant,
        )
    except (UnicodeDecodeError, json.JSONDecodeError, RecursionError) as error:
        raise ValueError(label + " is not strict JSON: " + str(error)) from error
    if type(value) is not dict:
        raise ValueError(label + " must be a JSON object")
    return value


def _fields(value: Any, expected: Sequence[str], *, label: str) -> Dict[str, Any]:
    if type(value) is not dict or set(value) != set(expected):
        raise ValueError(label + " has ambiguous fields")
    return value


def _string(value: Any, *, label: str) -> str:
    if type(value) is not str:
        raise ValueError(label + " must be a string")
    return value


def _enum_string(value: Any, allowed: Any, *, label: str) -> str:
    """Validate membership only after closing the JSON type.

    The explicit string check prevents lists or objects from reaching set/dict
    membership and leaking ``TypeError`` instead of a controlled contract error.
    """

    if type(value) is not str or value not in allowed:
        raise ValueError(label + " is not an allowed string")
    return value


def _exact(value: Any, expected: Any, *, label: str) -> None:
    """Compare one JSON scalar without bool/int/float equality aliases."""

    if type(value) is not type(expected) or value != expected:
        raise ValueError(label + " differs from the closed contract")


def _sha256(value: Any, *, label: str) -> str:
    if type(value) is not str or SHA256.fullmatch(value) is None:
        raise ValueError(label + " must be one lowercase SHA-256")
    return value


def _commit(value: Any, *, label: str) -> str:
    if type(value) is not str or COMMIT.fullmatch(value) is None:
        raise ValueError(label + " must be one lowercase 40-character commit")
    return value


def _signed64(value: Any, *, label: str, positive: bool = True) -> str:
    if (
        type(value) is not str
        or SIGNED_64.fullmatch(value) is None
        or int(value) > MAX_SIGNED_64
        or (positive and value == "0")
    ):
        raise ValueError(label + " must be a canonical signed-64-bit identifier")
    return value


def _identifier(value: Any, *, label: str) -> str:
    if type(value) is not str or IDENTIFIER.fullmatch(value) is None:
        raise ValueError(label + " must be a canonical identifier")
    return value


def _positive_int(value: Any, *, label: str, maximum: int = MAX_SIGNED_64) -> int:
    if type(value) is not int or not 0 < value <= maximum:
        raise ValueError(label + " must be a bounded positive integer")
    return value


def _nonnegative_int(value: Any, *, label: str, maximum: int = MAX_SIGNED_64) -> int:
    if type(value) is not int or not 0 <= value <= maximum:
        raise ValueError(label + " must be a bounded non-negative integer")
    return value


def _absolute_path(value: Any, *, label: str) -> str:
    if type(value) is not str:
        raise ValueError(
            label + " must be one bounded, control-free normalized non-root absolute path"
        )
    try:
        encoded = value.encode("utf-8", errors="strict")
    except UnicodeEncodeError as error:
        raise ValueError(
            label + " must be one bounded, control-free normalized non-root absolute path"
        ) from error
    if (
        value == "/"
        or value.startswith("//")
        or len(encoded) > MAX_PATH_BYTES
        or any(not character.isprintable() for character in value)
    ):
        raise ValueError(
            label + " must be one bounded, control-free normalized non-root absolute path"
        )
    path = PurePosixPath(value)
    if (
        not path.is_absolute()
        or path.as_posix() != value
        or any(part in {"", ".", ".."} for part in path.parts[1:])
    ):
        raise ValueError(
            label + " must be one bounded, control-free normalized non-root absolute path"
        )
    return value


def _file_reference(value: Any, *, label: str) -> Dict[str, Any]:
    item = _fields(value, ("artifact_id", "bytes", "sha256"), label=label)
    _signed64(item["artifact_id"], label=label + " artifact")
    _positive_int(item["bytes"], label=label + " bytes", maximum=MAX_RECORD_BYTES)
    _sha256(item["sha256"], label=label + " SHA-256")
    return item


def validate_pending_qualification(document: Mapping[str, Any]) -> Dict[str, Any]:
    """Accept only the exact all-null checked pending qualification."""

    if type(document) is not dict or not _json_equal(document, PENDING_QUALIFICATION):
        raise ValueError("Linux isolation qualification must remain exact all-null pending")
    return copy.deepcopy(document)


def validate_qualification(document: Mapping[str, Any]) -> Dict[str, Any]:
    """Accept pending only; every claimed qualification fails with the blocker."""

    if type(document) is dict and document.get("qualification") == "qualified":
        _unavailable()
    return validate_pending_qualification(document)


def inspect_provision_shape(document: Mapping[str, Any]) -> Dict[str, Any]:
    """Inspect a provision-shaped claim without granting it authority."""

    item = _fields(
        document,
        (
            "bootstrap",
            "helper",
            "installation",
            "integration",
            "policy",
            "qualification",
            "review",
            "rootfs",
            "schema",
            "schema_version",
        ),
        label="Linux isolation provision",
    )
    if (
        item["schema"] != PROVISION_SCHEMA
        or type(item["schema_version"]) is not int
        or item["schema_version"] != SCHEMA_VERSION
        or item["qualification"] != "qualified"
    ):
        raise ValueError("Linux isolation provision header is invalid")

    review = _fields(
        item["review"],
        ("artifact_id", "reviewed_by", "signer_fingerprint"),
        label="Linux isolation provision review",
    )
    artifact_ids = {_signed64(review["artifact_id"], label="review artifact")}
    if type(review["reviewed_by"]) is not str or REVIEWER.fullmatch(review["reviewed_by"]) is None:
        raise ValueError("Linux isolation reviewer is invalid")
    _sha256(review["signer_fingerprint"], label="provision signer fingerprint")

    bootstrap = _fields(
        item["bootstrap"],
        (
            "artifact_id",
            "build_command_sha256",
            "builder_image_digest",
            "compiler_tree_sha256",
            "provenance_sha256",
            "source_commit",
            "source_sha256",
        ),
        label="Linux isolation bootstrap",
    )
    artifact_ids.add(_signed64(bootstrap["artifact_id"], label="bootstrap artifact"))
    for field in (
        "build_command_sha256",
        "compiler_tree_sha256",
        "provenance_sha256",
        "source_sha256",
    ):
        _sha256(bootstrap[field], label="bootstrap " + field)
    _commit(bootstrap["source_commit"], label="bootstrap source commit")
    if (
        type(bootstrap["builder_image_digest"]) is not str
        or not bootstrap["builder_image_digest"].startswith("sha256:")
    ):
        raise ValueError("bootstrap builder image must use a SHA-256 OCI digest")
    _sha256(
        bootstrap["builder_image_digest"].removeprefix("sha256:"),
        label="bootstrap builder image digest",
    )

    helper = _fields(
        item["helper"],
        (
            "artifact_id",
            "bytes",
            "dt_needed",
            "elf_machine",
            "pt_interp",
            "sha256",
            "source_sha256",
            "static",
            "writable_executable_segments",
        ),
        label="Linux isolation helper",
    )
    artifact_ids.add(_signed64(helper["artifact_id"], label="helper artifact"))
    _positive_int(helper["bytes"], label="helper bytes", maximum=1024 * 1024 * 1024)
    _sha256(helper["sha256"], label="helper SHA-256")
    _sha256(helper["source_sha256"], label="helper source SHA-256")
    if (
        helper["static"] is not True
        or helper["pt_interp"] is not False
        or helper["dt_needed"] is not False
        or helper["writable_executable_segments"] is not False
    ):
        raise ValueError("helper does not satisfy the static ELF contract")
    _enum_string(
        helper["elf_machine"], ARCHITECTURES, label="helper ELF architecture"
    )

    rootfs = _fields(
        item["rootfs"],
        (
            "artifact_id",
            "manifest_bytes",
            "manifest_records",
            "manifest_sha256",
            "platform",
            "readonly_provisioning",
            "tree_sha256",
        ),
        label="Linux isolation rootfs",
    )
    artifact_ids.add(_signed64(rootfs["artifact_id"], label="rootfs artifact"))
    _positive_int(rootfs["manifest_bytes"], label="rootfs manifest bytes", maximum=MAX_RECORD_BYTES)
    _positive_int(rootfs["manifest_records"], label="rootfs manifest records", maximum=1_000_000)
    _sha256(rootfs["manifest_sha256"], label="rootfs manifest SHA-256")
    _sha256(rootfs["tree_sha256"], label="rootfs tree SHA-256")
    if rootfs["platform"] != "linux/" + helper["elf_machine"] or rootfs["readonly_provisioning"] is not True:
        raise ValueError("rootfs platform or read-only provisioning differs")

    policy = _fields(
        item["policy"],
        (
            "landlock_abi_maximum",
            "landlock_abi_minimum",
            "profiles",
            "seccomp_bpf_sha256",
            "source_sha256",
        ),
        label="Linux isolation policy",
    )
    if (
        type(policy["landlock_abi_minimum"]) is not int
        or type(policy["landlock_abi_maximum"]) is not int
        or policy["landlock_abi_minimum"] != 6
        or policy["landlock_abi_maximum"] < policy["landlock_abi_minimum"]
        or policy["profiles"] != list(PROFILES)
    ):
        raise ValueError("Linux isolation policy version range or profiles differ")
    _sha256(policy["seccomp_bpf_sha256"], label="seccomp BPF SHA-256")
    _sha256(policy["source_sha256"], label="policy source SHA-256")

    integration = _fields(
        item["integration"],
        ("artifact_id", "architecture", "kernel_release", "landlock_abi", "passed", "suite_sha256"),
        label="Linux isolation integration",
    )
    artifact_ids.add(_signed64(integration["artifact_id"], label="integration artifact"))
    if (
        type(integration["architecture"]) is not str
        or integration["architecture"] != helper["elf_machine"]
        or type(integration["kernel_release"]) is not str
        or KERNEL_RELEASE.fullmatch(integration["kernel_release"]) is None
        or type(integration["landlock_abi"]) is not int
        or not policy["landlock_abi_minimum"]
        <= integration["landlock_abi"]
        <= policy["landlock_abi_maximum"]
        or integration["passed"] is not True
    ):
        raise ValueError("Linux integration claim differs from its provision")
    _sha256(integration["suite_sha256"], label="integration suite SHA-256")

    installation = _fields(
        item["installation"],
        ("helper_path", "installation_id", "rootfs_path", "trust_record_sha256"),
        label="Linux isolation installation",
    )
    if installation["helper_path"] != "/usr/local/libexec/iroha-linux-isolate-v1":
        raise ValueError("installed helper path differs")
    _absolute_path(installation["rootfs_path"], label="installed rootfs")
    _identifier(installation["installation_id"], label="installation ID")
    _sha256(installation["trust_record_sha256"], label="trust record SHA-256")
    if len(artifact_ids) != 5:
        raise ValueError("provision artifacts must have distinct signed-64-bit IDs")
    return copy.deepcopy(item)


def validate_provision(document: Mapping[str, Any]) -> None:
    """Reject even a well-shaped provision because version one is data-only."""

    inspect_provision_shape(document)
    _unavailable()


def _validate_replay(value: Any, *, label: str) -> Dict[str, Any]:
    replay = _fields(
        value,
        ("nonce", "replay_namespace", "run_attempt", "run_id"),
        label=label,
    )
    _sha256(replay["nonce"], label=label + " nonce")
    _identifier(replay["replay_namespace"], label=label + " namespace")
    _signed64(replay["run_id"], label=label + " run ID")
    _signed64(replay["run_attempt"], label=label + " run attempt")
    return replay


def _validate_network(value: Any, *, label: str) -> Dict[str, Any]:
    network = _fields(value, ("mode", "tcp_ports"), label=label)
    _enum_string(network["mode"], NETWORK_MODES, label=label + " mode")
    if type(network["tcp_ports"]) is not list:
        raise ValueError(label + " mode or ports are invalid")
    ports = network["tcp_ports"]
    if any(type(port) is not int or not 1024 <= port <= 65535 for port in ports):
        raise ValueError(label + " ports must be non-privileged TCP ports")
    if ports != sorted(set(ports)):
        raise ValueError(label + " ports must be sorted and unique")
    if (network["mode"] == "offline" and ports) or (
        network["mode"] == "loopback" and not ports
    ):
        raise ValueError(label + " mode and port inventory disagree")
    return network


def _validate_fd_records(value: Any, *, role: str) -> None:
    if type(value) is not list:
        raise ValueError("Linux isolation request FDs must be a list")
    expected_roles = list(FD_POLICIES)
    if role != "paired-profiles":
        expected_roles.remove("source-b")
    if [record.get("role") if type(record) is dict else None for record in value] != expected_roles:
        raise ValueError("Linux isolation request FD roles differ")
    for record in value:
        item = _fields(record, ("access", "fd", "role"), label="request FD")
        expected = FD_POLICIES[item["role"]]
        _exact(
            item["fd"],
            expected["fd"],
            label="Linux isolation request FD policy number",
        )
        _exact(
            item["access"],
            expected["access"],
            label="Linux isolation request FD policy access",
        )


def _validate_mount_records(value: Any, *, role: str) -> Dict[str, str]:
    if type(value) is not list:
        raise ValueError("Linux isolation mounts must be a list")
    expected_roles = list(MOUNT_POLICIES)
    if role != "paired-profiles":
        expected_roles.remove("source-b")
    if [record.get("role") if type(record) is dict else None for record in value] != expected_roles:
        raise ValueError("Linux isolation mount roles differ")
    identities: Dict[str, str] = {}
    for record in value:
        item = _fields(
            record,
            (
                "executable",
                "filesystem",
                "identity_sha256",
                "nodev",
                "nosuid",
                "recursive",
                "role",
                "source_fd",
                "target",
                "writable",
            ),
            label="request mount",
        )
        expected = MOUNT_POLICIES[item["role"]]
        for field, expected_value in expected.items():
            _exact(
                item[field],
                expected_value,
                label=(
                    "Linux isolation mount policy " + item["role"] + " " + field
                ),
            )
        if item["filesystem"] == "bind":
            identities[item["role"]] = _sha256(
                item["identity_sha256"], label=item["role"] + " mount identity"
            )
        elif item["identity_sha256"] is not None:
            raise ValueError("synthetic mounts may not claim a source identity")
    return identities


def _validate_request_policy(value: Any, *, network_mode: str) -> Dict[str, Any]:
    policy = _fields(
        value,
        (
            "architecture",
            "audit_arch",
            "helper_signals_allowed",
            "landlock_abi_maximum",
            "landlock_abi_minimum",
            "namespaces",
            "policy_sha256",
            "profile",
            "seccomp_bpf_sha256",
            "unknown_syscall_action",
            "wrong_arch_action",
            "x32_action",
            "zero_descendants_required",
        ),
        label="Linux isolation request policy",
    )
    expected_profile = "loopback-build-v1" if network_mode == "loopback" else "offline-build-v1"
    _enum_string(
        policy["architecture"], ARCHITECTURES, label="request policy architecture"
    )
    if (
        policy["profile"] != expected_profile
        or policy["audit_arch"] != ARCHITECTURES.get(policy["architecture"])
        or type(policy["landlock_abi_minimum"]) is not int
        or type(policy["landlock_abi_maximum"]) is not int
        or policy["landlock_abi_minimum"] != 6
        or policy["landlock_abi_maximum"] < policy["landlock_abi_minimum"]
        or policy["namespaces"] != list(NAMESPACES)
        or policy["unknown_syscall_action"] != "errno:EPERM"
        or policy["wrong_arch_action"] != "kill-process"
        or policy["x32_action"] != "errno:EPERM"
        or policy["helper_signals_allowed"] is not False
        or policy["zero_descendants_required"] is not True
    ):
        raise ValueError("Linux isolation request policy is not closed")
    _sha256(policy["policy_sha256"], label="request policy SHA-256")
    _sha256(policy["seccomp_bpf_sha256"], label="request seccomp BPF SHA-256")
    return policy


def validate_request(document: Mapping[str, Any]) -> Dict[str, Any]:
    """Validate one blocked, execution-free request description."""

    item = _fields(
        document,
        (
            "activity",
            "blockers",
            "command",
            "fds",
            "input_bindings",
            "mounts",
            "network",
            "policy",
            "provision_sha256",
            "replay",
            "role",
            "schema",
            "schema_version",
            "status",
        ),
        label="Linux isolation request",
    )
    if (
        item["schema"] != REQUEST_SCHEMA
        or type(item["schema_version"]) is not int
        or item["schema_version"] != SCHEMA_VERSION
        or item["status"] != "blocked"
        or item["blockers"] != [KERNEL_BLOCKER]
        or item["role"] not in EXECUTION_ROLES
    ):
        raise ValueError("Linux isolation request header is invalid")
    activity = _fields(item["activity"], ACTIVITY_FIELDS, label="request activity")
    if any(activity[field] is not False for field in ACTIVITY_FIELDS):
        raise ValueError("blocked Linux isolation request may not enable activity")
    _sha256(item["provision_sha256"], label="request provision SHA-256")
    _validate_replay(item["replay"], label="request replay")

    command = _fields(
        item["command"],
        ("argv_sha256", "entrypoint", "environment_sha256"),
        label="request command",
    )
    _absolute_path(command["entrypoint"], label="request entrypoint")
    _sha256(command["argv_sha256"], label="request argv SHA-256")
    _sha256(command["environment_sha256"], label="request environment SHA-256")

    bindings = item["input_bindings"]
    if type(bindings) is not list or not bindings:
        raise ValueError("request input bindings must be a non-empty list")
    observed = []
    kinds = set()
    binding_digests: Dict[tuple[str, str], str] = {}
    for binding in bindings:
        value = _fields(binding, ("kind", "role", "sha256"), label="request input binding")
        _enum_string(value["kind"], INPUT_KINDS, label="request input binding kind")
        _identifier(value["role"], label="request input role")
        _sha256(value["sha256"], label="request input SHA-256")
        coordinate = (value["kind"], value["role"])
        if coordinate in observed:
            raise ValueError("request input bindings collide")
        observed.append(coordinate)
        kinds.add(value["kind"])
        binding_digests[coordinate] = value["sha256"]
    if observed != sorted(observed) or not REQUIRED_INPUT_KINDS.issubset(kinds):
        raise ValueError("request input bindings are incomplete or noncanonical")

    network = _validate_network(item["network"], label="request network")
    if network["mode"] != ROLE_NETWORK_MODES[item["role"]]:
        raise ValueError("request role and network mode disagree")
    _validate_request_policy(item["policy"], network_mode=network["mode"])
    _validate_fd_records(item["fds"], role=item["role"])
    mount_identities = _validate_mount_records(item["mounts"], role=item["role"])
    expected_sources = ROLE_SOURCE_ROLES[item["role"]]
    observed_sources = tuple(
        binding_role
        for binding_kind, binding_role in observed
        if binding_kind == "source-manifest"
    )
    if observed_sources != expected_sources:
        raise ValueError("request source bindings differ for execution role")
    for source_role in expected_sources:
        if (
            binding_digests[("source-manifest", source_role)]
            != mount_identities[source_role]
        ):
            raise ValueError("request source binding differs from mount identity")
    return copy.deepcopy(item)


def _validate_entry_shape(document: Mapping[str, Any]) -> Dict[str, Any]:
    item = _fields(
        document,
        (
            "fds",
            "kernel",
            "lifecycle",
            "mounts_sha256",
            "namespaces",
            "network",
            "provision_sha256",
            "replay",
            "request_sha256",
            "role",
            "schema",
            "schema_version",
            "status",
            "trust",
        ),
        label="Linux isolation entry",
    )
    if (
        item["schema"] != ENTRY_SCHEMA
        or type(item["schema_version"]) is not int
        or item["schema_version"] != SCHEMA_VERSION
        or item["status"] != "enforced"
        or item["role"] not in EXECUTION_ROLES
    ):
        raise ValueError("Linux isolation entry header is invalid")
    for field in ("mounts_sha256", "provision_sha256", "request_sha256"):
        _sha256(item[field], label="entry " + field)
    _validate_replay(item["replay"], label="entry replay")

    trust = _fields(
        item["trust"],
        (
            "bootstrap_manifest_sha256",
            "helper_sha256",
            "installation_id",
            "policy_sha256",
            "rootfs_manifest_sha256",
            "trust_record_sha256",
        ),
        label="entry trust",
    )
    for field in (
        "bootstrap_manifest_sha256",
        "helper_sha256",
        "policy_sha256",
        "rootfs_manifest_sha256",
        "trust_record_sha256",
    ):
        _sha256(trust[field], label="entry trust " + field)
    _identifier(trust["installation_id"], label="entry installation ID")

    kernel = _fields(
        item["kernel"],
        ("dumpable", "landlock", "no_new_privs", "release", "seccomp"),
        label="entry kernel",
    )
    if (
        kernel["dumpable"] is not False
        or kernel["no_new_privs"] is not True
        or type(kernel["release"]) is not str
        or KERNEL_RELEASE.fullmatch(kernel["release"]) is None
    ):
        raise ValueError("entry kernel process facts are invalid")
    landlock = _fields(
        kernel["landlock"],
        ("abi", "handled_fs", "handled_net", "rules_sha256", "scoped"),
        label="entry Landlock",
    )
    if (
        type(landlock["abi"]) is not int
        or landlock["abi"] < 6
        or landlock["handled_fs"] != list(LANDLOCK_FS_ACCESS)
        or landlock["handled_net"] != list(LANDLOCK_NET_ACCESS)
        or landlock["scoped"] != list(LANDLOCK_SCOPES)
    ):
        raise ValueError("entry Landlock policy is incomplete")
    _sha256(landlock["rules_sha256"], label="entry Landlock rules SHA-256")
    seccomp = _fields(
        kernel["seccomp"],
        (
            "architecture",
            "audit_arch",
            "bpf_sha256",
            "mode",
            "tsync",
            "unknown_syscall_action",
            "wrong_arch_action",
            "x32_action",
        ),
        label="entry seccomp",
    )
    _enum_string(
        seccomp["architecture"], ARCHITECTURES, label="entry seccomp architecture"
    )
    if (
        seccomp["audit_arch"] != ARCHITECTURES.get(seccomp["architecture"])
        or type(seccomp["mode"]) is not int
        or seccomp["mode"] != 2
        or seccomp["tsync"] is not True
        or seccomp["unknown_syscall_action"] != "errno:EPERM"
        or seccomp["wrong_arch_action"] != "kill-process"
        or seccomp["x32_action"] != "errno:EPERM"
    ):
        raise ValueError("entry seccomp policy is incomplete")
    _sha256(seccomp["bpf_sha256"], label="entry seccomp BPF SHA-256")

    namespaces = _fields(item["namespaces"], NAMESPACES, label="entry namespaces")
    for name in NAMESPACES:
        expected = ("inode", "isolated")
        if name == "user":
            expected = ("gid_map", "inode", "isolated", "setgroups", "uid_map")
        value = _fields(namespaces[name], expected, label="entry " + name + " namespace")
        _positive_int(value["inode"], label=name + " namespace inode")
        if value["isolated"] is not True:
            raise ValueError(name + " namespace is not isolated")
        if name == "user" and (
            type(value["uid_map"]) is not str
            or UID_MAP.fullmatch(value["uid_map"]) is None
            or type(value["gid_map"]) is not str
            or UID_MAP.fullmatch(value["gid_map"]) is None
            or value["setgroups"] != "deny"
        ):
            raise ValueError("entry user namespace mapping is invalid")

    network = _fields(
        item["network"],
        ("interfaces", "loopback_up", "mode", "routes", "tcp_ports"),
        label="entry network",
    )
    _validate_network(
        {"mode": network["mode"], "tcp_ports": network["tcp_ports"]},
        label="entry network",
    )
    if network["mode"] != ROLE_NETWORK_MODES[item["role"]]:
        raise ValueError("entry role and network mode disagree")
    if network["interfaces"] != ["lo"] or network["routes"] != [] or (
        network["loopback_up"] is not (network["mode"] == "loopback")
    ):
        raise ValueError("entry network namespace inventory is invalid")

    fds = _fields(
        item["fds"],
        ("close_range_unshare", "entry_fd", "workload"),
        label="entry FDs",
    )
    if (
        fds["close_range_unshare"] is not True
        or type(fds["entry_fd"]) is not int
        or fds["entry_fd"] != 3
        or type(fds["workload"]) is not list
        or len(fds["workload"]) != 4
        or any(type(value) is not int for value in fds["workload"])
        or fds["workload"] != [0, 1, 2, 3]
    ):
        raise ValueError("entry workload descriptor table is not exact")
    lifecycle = _fields(
        item["lifecycle"],
        (
            "helper_signals_sent",
            "pid1",
            "subreaper",
            "supervisor_pid",
            "workload_pid",
        ),
        label="entry lifecycle",
    )
    if (
        type(lifecycle["helper_signals_sent"]) is not int
        or lifecycle["helper_signals_sent"] != 0
        or lifecycle["pid1"] is not True
        or lifecycle["subreaper"] is not True
        or type(lifecycle["supervisor_pid"]) is not int
        or lifecycle["supervisor_pid"] != 1
        or type(lifecycle["workload_pid"]) is not int
        or lifecycle["workload_pid"] != 2
    ):
        raise ValueError("entry PID1 lifecycle is not exact")
    return copy.deepcopy(item)


def inspect_entry_shape(document: Mapping[str, Any]) -> Dict[str, Any]:
    """Inspect entry-shaped data without accepting it as kernel evidence."""

    return _validate_entry_shape(document)


def validate_entry(document: Mapping[str, Any]) -> None:
    """Reject an entry claim until a successor review enables the backend."""

    _validate_entry_shape(document)
    _unavailable()


def _validate_terminal_shape(document: Mapping[str, Any]) -> Dict[str, Any]:
    item = _fields(
        document,
        (
            "entry_sha256",
            "lifecycle",
            "provision_sha256",
            "replay",
            "request_sha256",
            "role",
            "schema",
            "schema_version",
            "status",
            "workload",
        ),
        label="Linux isolation terminal receipt",
    )
    if (
        item["schema"] != TERMINAL_SCHEMA
        or type(item["schema_version"]) is not int
        or item["schema_version"] != SCHEMA_VERSION
        or item["status"] != "complete"
        or item["role"] not in EXECUTION_ROLES
    ):
        raise ValueError("Linux isolation terminal receipt header is invalid")
    for field in ("entry_sha256", "provision_sha256", "request_sha256"):
        _sha256(item[field], label="terminal " + field)
    _validate_replay(item["replay"], label="terminal replay")
    workload = _fields(item["workload"], ("exit_code", "exit_kind", "signal"), label="terminal workload")
    if (
        workload["exit_kind"] != "code"
        or type(workload["exit_code"]) is not int
        or not 0 <= workload["exit_code"] <= 255
        or workload["signal"] is not None
    ):
        raise ValueError("terminal workload did not exit naturally")
    lifecycle = _fields(
        item["lifecycle"],
        (
            "adopted_descendants_reaped",
            "descendants_remaining",
            "helper_signals_sent",
            "leader_reaped",
            "proc_pids",
            "waitid_echild",
        ),
        label="terminal lifecycle",
    )
    _nonnegative_int(
        lifecycle["adopted_descendants_reaped"],
        label="terminal adopted descendants",
    )
    _nonnegative_int(
        lifecycle["descendants_remaining"],
        label="terminal descendants remaining",
    )
    _nonnegative_int(
        lifecycle["helper_signals_sent"],
        label="terminal helper signals sent",
    )
    if (
        lifecycle["descendants_remaining"] != 0
        or lifecycle["helper_signals_sent"] != 0
        or lifecycle["leader_reaped"] is not True
        or type(lifecycle["proc_pids"]) is not list
        or len(lifecycle["proc_pids"]) != 1
        or type(lifecycle["proc_pids"][0]) is not int
        or lifecycle["proc_pids"] != [1]
        or lifecycle["waitid_echild"] is not True
    ):
        raise ValueError("terminal receipt lacks zero-descendant proof")
    return copy.deepcopy(item)


def inspect_terminal_shape(document: Mapping[str, Any]) -> Dict[str, Any]:
    """Inspect terminal-shaped data without accepting it as kernel evidence."""

    return _validate_terminal_shape(document)


def validate_terminal(document: Mapping[str, Any]) -> None:
    """Reject a terminal claim until a successor review enables the backend."""

    _validate_terminal_shape(document)
    _unavailable()


def _validate_execution_seal_shape(document: Mapping[str, Any]) -> Dict[str, Any]:
    item = _fields(
        document,
        (
            "entry",
            "provision_sha256",
            "replay",
            "request_sha256",
            "result_manifest",
            "role",
            "schema",
            "schema_version",
            "status",
            "terminal",
        ),
        label="Linux isolation execution seal",
    )
    if (
        item["schema"] != EXECUTION_SEAL_SCHEMA
        or type(item["schema_version"]) is not int
        or item["schema_version"] != SCHEMA_VERSION
        or item["status"] != "complete"
        or item["role"] not in EXECUTION_ROLES
    ):
        raise ValueError("Linux isolation execution seal header is invalid")
    _sha256(item["provision_sha256"], label="seal provision SHA-256")
    _sha256(item["request_sha256"], label="seal request SHA-256")
    _validate_replay(item["replay"], label="seal replay")
    references = {
        "entry": _file_reference(item["entry"], label="seal entry"),
        "terminal": _file_reference(item["terminal"], label="seal terminal"),
        "result_manifest": _file_reference(
            item["result_manifest"], label="seal result manifest"
        ),
    }
    artifact_ids = {reference["artifact_id"] for reference in references.values()}
    if len(artifact_ids) != len(references):
        raise ValueError("execution-seal artifacts must be distinct")
    return copy.deepcopy(item)


def inspect_execution_seal_shape(document: Mapping[str, Any]) -> Dict[str, Any]:
    """Inspect seal-shaped data without accepting it as execution evidence."""

    return _validate_execution_seal_shape(document)


def validate_execution_seal(document: Mapping[str, Any]) -> None:
    """Reject an execution seal until a successor review enables the backend."""

    _validate_execution_seal_shape(document)
    _unavailable()


def authorize_execution(*_records: Mapping[str, Any]) -> None:
    """Version one has no authorization transition under any input combination."""

    _unavailable()
