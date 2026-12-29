"""Mutation tests for the execution-disabled Linux isolation contracts."""

from __future__ import annotations

from copy import deepcopy
import hashlib
import json
from pathlib import Path
import sys
from typing import Any, Dict

import pytest


ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import linux_isolation_contract as CONTRACT  # noqa: E402


def _digest(label: str) -> str:
    return hashlib.sha256(label.encode("utf-8")).hexdigest()


def _roundtrip(value: Any) -> Any:
    """Exercise validators with values representable at the strict JSON boundary."""

    return json.loads(json.dumps(value, allow_nan=False))


def _provision() -> Dict[str, Any]:
    return {
        "bootstrap": {
            "artifact_id": "102",
            "build_command_sha256": _digest("build-command"),
            "builder_image_digest": "sha256:" + _digest("builder-image"),
            "compiler_tree_sha256": _digest("compiler-tree"),
            "provenance_sha256": _digest("provenance"),
            "source_commit": "a" * 40,
            "source_sha256": _digest("bootstrap-source"),
        },
        "helper": {
            "artifact_id": "103",
            "bytes": 4096,
            "dt_needed": False,
            "elf_machine": "x86_64",
            "pt_interp": False,
            "sha256": _digest("helper"),
            "source_sha256": _digest("helper-source"),
            "static": True,
            "writable_executable_segments": False,
        },
        "installation": {
            "helper_path": "/usr/local/libexec/iroha-linux-isolate-v1",
            "installation_id": "iroha-linux-isolation-test-v1",
            "rootfs_path": "/usr/local/libexec/iroha-linux-isolate-v1.rootfs/test/root",
            "trust_record_sha256": _digest("trust-record"),
        },
        "integration": {
            "artifact_id": "105",
            "architecture": "x86_64",
            "kernel_release": "6.12.1-test",
            "landlock_abi": 6,
            "passed": True,
            "suite_sha256": _digest("integration-suite"),
        },
        "policy": {
            "landlock_abi_maximum": 6,
            "landlock_abi_minimum": 6,
            "profiles": list(CONTRACT.PROFILES),
            "seccomp_bpf_sha256": _digest("seccomp-bpf"),
            "source_sha256": _digest("policy-source"),
        },
        "qualification": "qualified",
        "review": {
            "artifact_id": "101",
            "reviewed_by": "independent-reviewer",
            "signer_fingerprint": _digest("signer"),
        },
        "rootfs": {
            "artifact_id": "104",
            "manifest_bytes": 8192,
            "manifest_records": 64,
            "manifest_sha256": _digest("rootfs-manifest"),
            "platform": "linux/x86_64",
            "readonly_provisioning": True,
            "tree_sha256": _digest("rootfs-tree"),
        },
        "schema": CONTRACT.PROVISION_SCHEMA,
        "schema_version": CONTRACT.SCHEMA_VERSION,
    }


def _replay() -> Dict[str, Any]:
    return {
        "nonce": _digest("fresh-nonce"),
        "replay_namespace": "iroha-isolation-test",
        "run_attempt": "2",
        "run_id": "123456789",
    }


def _fd_records(role: str) -> list[Dict[str, Any]]:
    records = []
    for fd_role, expected in CONTRACT.FD_POLICIES.items():
        if fd_role == "source-b" and role != "paired-profiles":
            continue
        records.append({"role": fd_role, **expected})
    return records


def _mount_records(role: str) -> list[Dict[str, Any]]:
    records = []
    for mount_role, expected in CONTRACT.MOUNT_POLICIES.items():
        if mount_role == "source-b" and role != "paired-profiles":
            continue
        records.append(
            {
                "role": mount_role,
                **deepcopy(expected),
                "identity_sha256": (
                    _digest(mount_role)
                    if mount_role in {"source-a", "source-b"}
                    else _digest("mount:" + mount_role)
                    if expected["filesystem"] == "bind"
                    else None
                ),
            }
        )
    return records


def _request(
    role: str = "paired-profiles", network_mode: str = "offline"
) -> Dict[str, Any]:
    input_bindings = [
        {
            "kind": "control-manifest",
            "role": "control",
            "sha256": _digest("control-manifest"),
        },
        {"kind": "policy", "role": "kernel", "sha256": _digest("policy")},
        {
            "kind": "rootfs-manifest",
            "role": "rootfs",
            "sha256": _digest("rootfs-manifest"),
        },
        {
            "kind": "source-manifest",
            "role": "source-a",
            "sha256": _digest("source-a"),
        },
        {
            "kind": "toolchain-tree",
            "role": "rust",
            "sha256": _digest("toolchain"),
        },
    ]
    if role == "paired-profiles":
        input_bindings.append(
            {
                "kind": "source-manifest",
                "role": "source-b",
                "sha256": _digest("source-b"),
            }
        )
    input_bindings.sort(key=lambda item: (item["kind"], item["role"]))
    ports = [18080, 18081] if network_mode == "loopback" else []
    return {
        "activity": {field: False for field in CONTRACT.ACTIVITY_FIELDS},
        "blockers": [CONTRACT.KERNEL_BLOCKER],
        "command": {
            "argv_sha256": _digest("argv"),
            "entrypoint": "/opt/iroha/executor-v1",
            "environment_sha256": _digest("environment"),
        },
        "fds": _fd_records(role),
        "input_bindings": input_bindings,
        "mounts": _mount_records(role),
        "network": {"mode": network_mode, "tcp_ports": ports},
        "policy": {
            "architecture": "x86_64",
            "audit_arch": "0xc000003e",
            "helper_signals_allowed": False,
            "landlock_abi_maximum": 6,
            "landlock_abi_minimum": 6,
            "namespaces": list(CONTRACT.NAMESPACES),
            "policy_sha256": _digest("policy"),
            "profile": (
                "loopback-build-v1"
                if network_mode == "loopback"
                else "offline-build-v1"
            ),
            "seccomp_bpf_sha256": _digest("seccomp-bpf"),
            "unknown_syscall_action": "errno:EPERM",
            "wrong_arch_action": "kill-process",
            "x32_action": "errno:EPERM",
            "zero_descendants_required": True,
        },
        "provision_sha256": _digest("provision"),
        "replay": _replay(),
        "role": role,
        "schema": CONTRACT.REQUEST_SCHEMA,
        "schema_version": CONTRACT.SCHEMA_VERSION,
        "status": "blocked",
    }


def _entry(role: str = "paired-profiles", mode: str = "offline") -> Dict[str, Any]:
    namespaces: Dict[str, Any] = {
        name: {"inode": index + 100, "isolated": True}
        for index, name in enumerate(CONTRACT.NAMESPACES)
    }
    namespaces["user"].update(
        gid_map="0 1000 1", setgroups="deny", uid_map="0 1000 1"
    )
    return {
        "fds": {
            "close_range_unshare": True,
            "entry_fd": 3,
            "workload": [0, 1, 2, 3],
        },
        "kernel": {
            "dumpable": False,
            "landlock": {
                "abi": 6,
                "handled_fs": list(CONTRACT.LANDLOCK_FS_ACCESS),
                "handled_net": list(CONTRACT.LANDLOCK_NET_ACCESS),
                "rules_sha256": _digest("landlock-rules"),
                "scoped": list(CONTRACT.LANDLOCK_SCOPES),
            },
            "no_new_privs": True,
            "release": "6.12.1-test",
            "seccomp": {
                "architecture": "x86_64",
                "audit_arch": "0xc000003e",
                "bpf_sha256": _digest("seccomp-bpf"),
                "mode": 2,
                "tsync": True,
                "unknown_syscall_action": "errno:EPERM",
                "wrong_arch_action": "kill-process",
                "x32_action": "errno:EPERM",
            },
        },
        "lifecycle": {
            "helper_signals_sent": 0,
            "pid1": True,
            "subreaper": True,
            "supervisor_pid": 1,
            "workload_pid": 2,
        },
        "mounts_sha256": _digest("mounts"),
        "namespaces": namespaces,
        "network": {
            "interfaces": ["lo"],
            "loopback_up": mode == "loopback",
            "mode": mode,
            "routes": [],
            "tcp_ports": [18080, 18081] if mode == "loopback" else [],
        },
        "provision_sha256": _digest("provision"),
        "replay": _replay(),
        "request_sha256": _digest("request"),
        "role": role,
        "schema": CONTRACT.ENTRY_SCHEMA,
        "schema_version": CONTRACT.SCHEMA_VERSION,
        "status": "enforced",
        "trust": {
            "bootstrap_manifest_sha256": _digest("bootstrap-manifest"),
            "helper_sha256": _digest("helper"),
            "installation_id": "iroha-linux-isolation-test-v1",
            "policy_sha256": _digest("policy"),
            "rootfs_manifest_sha256": _digest("rootfs-manifest"),
            "trust_record_sha256": _digest("trust-record"),
        },
    }


def _terminal(role: str = "paired-profiles") -> Dict[str, Any]:
    return {
        "entry_sha256": _digest("entry"),
        "lifecycle": {
            "adopted_descendants_reaped": 7,
            "descendants_remaining": 0,
            "helper_signals_sent": 0,
            "leader_reaped": True,
            "proc_pids": [1],
            "waitid_echild": True,
        },
        "provision_sha256": _digest("provision"),
        "replay": _replay(),
        "request_sha256": _digest("request"),
        "role": role,
        "schema": CONTRACT.TERMINAL_SCHEMA,
        "schema_version": CONTRACT.SCHEMA_VERSION,
        "status": "complete",
        "workload": {"exit_code": 0, "exit_kind": "code", "signal": None},
    }


def _seal(role: str = "paired-profiles") -> Dict[str, Any]:
    def reference(artifact_id: str, label: str) -> Dict[str, Any]:
        return {
            "artifact_id": artifact_id,
            "bytes": 256,
            "sha256": _digest(label),
        }

    return {
        "entry": reference("201", "entry"),
        "provision_sha256": _digest("provision"),
        "replay": _replay(),
        "request_sha256": _digest("request"),
        "result_manifest": reference("203", "result-manifest"),
        "role": role,
        "schema": CONTRACT.EXECUTION_SEAL_SCHEMA,
        "schema_version": CONTRACT.SCHEMA_VERSION,
        "status": "complete",
        "terminal": reference("202", "terminal"),
    }


def _blocked(callback: Any, document: Dict[str, Any]) -> None:
    with pytest.raises(CONTRACT.KernelIsolationUnavailable) as error:
        callback(document)
    assert str(error.value) == CONTRACT.KERNEL_BLOCKER


def test_checked_qualification_is_exact_all_null_pending() -> None:
    path = ROOT / "ci/linux_isolation_qualification.json"
    payload = path.read_bytes()
    document = CONTRACT.strict_json(payload, label="checked qualification")

    assert CONTRACT.validate_pending_qualification(document) == document
    assert CONTRACT.validate_qualification(document) == document
    assert document == CONTRACT.PENDING_QUALIFICATION
    assert CONTRACT.canonical_json_bytes(document).endswith(b"\n")


@pytest.mark.parametrize(
    "mutation",
    (
        lambda value: value.update(qualification="qualified"),
        lambda value: value["helper"].update(sha256=_digest("claim")),
        lambda value: value["policy"].update(landlock_abi_minimum=6),
        lambda value: value.update(extra=None),
    ),
)
def test_pending_qualification_rejects_every_claim_or_extra_field(mutation: Any) -> None:
    document = deepcopy(CONTRACT.PENDING_QUALIFICATION)
    mutation(document)
    if document.get("qualification") == "qualified":
        _blocked(CONTRACT.validate_qualification, document)
    else:
        with pytest.raises(ValueError, match="exact all-null pending"):
            CONTRACT.validate_pending_qualification(document)


def test_strict_json_rejects_duplicate_and_nonfinite_values() -> None:
    with pytest.raises(ValueError, match="duplicate JSON field"):
        CONTRACT.strict_json(b'{"a":1,"a":2}', label="duplicate")
    with pytest.raises(ValueError, match="non-finite"):
        CONTRACT.strict_json(b'{"a":NaN}', label="NaN")


def test_canonical_json_rejects_nonfinite_and_oversize_values() -> None:
    with pytest.raises(ValueError, match="canonicalizable"):
        CONTRACT.canonical_json_bytes({"value": float("nan")})
    with pytest.raises(ValueError, match="byte limit"):
        CONTRACT.canonical_json_bytes({"value": "x" * CONTRACT.MAX_RECORD_BYTES})


def test_provision_shape_binds_bootstrap_helper_rootfs_policy_and_integration() -> None:
    provision = _provision()
    assert CONTRACT.inspect_provision_shape(provision) == provision
    _blocked(CONTRACT.validate_provision, provision)
    _blocked(CONTRACT.authorize_execution, provision)


@pytest.mark.parametrize(
    "mutation, message",
    (
        (
            lambda value: value["helper"].update(
                artifact_id=str(CONTRACT.MAX_SIGNED_64 + 1)
            ),
            "signed-64-bit",
        ),
        (
            lambda value: value["rootfs"].update(readonly_provisioning=False),
            "read-only provisioning",
        ),
        (
            lambda value: value["policy"].update(landlock_abi_minimum=5),
            "version range",
        ),
        (
            lambda value: value["integration"].update(passed=False),
            "integration claim",
        ),
        (
            lambda value: value["integration"].update(
                artifact_id=value["helper"]["artifact_id"]
            ),
            "distinct",
        ),
    ),
)
def test_provision_shape_rejects_identity_and_policy_mutations(
    mutation: Any, message: str
) -> None:
    provision = _provision()
    mutation(provision)
    with pytest.raises(ValueError, match=message):
        CONTRACT.inspect_provision_shape(provision)


@pytest.mark.parametrize(
    "field, value",
    (
        ("bytes", True),
        ("bytes", 4096.0),
    ),
)
def test_json_roundtrip_rejects_provision_numeric_type_aliases(
    field: str, value: Any
) -> None:
    provision = _provision()
    provision["helper"][field] = value
    with pytest.raises(ValueError):
        CONTRACT.inspect_provision_shape(_roundtrip(provision))


def test_json_roundtrip_rejects_float_landlock_abi_alias() -> None:
    provision = _provision()
    provision["policy"]["landlock_abi_minimum"] = 6.0
    with pytest.raises(ValueError, match="version range"):
        CONTRACT.inspect_provision_shape(_roundtrip(provision))


@pytest.mark.parametrize("role", CONTRACT.EXECUTION_ROLES)
def test_blocked_request_closes_every_execution_role(role: str) -> None:
    mode = "loopback" if role.startswith("nexus-") else "offline"
    request = _request(role, mode)
    assert CONTRACT.validate_request(request) == request
    assert all(value is False for value in request["activity"].values())
    _blocked(CONTRACT.authorize_execution, request)


@pytest.mark.parametrize("role", CONTRACT.EXECUTION_ROLES)
def test_json_roundtrip_closes_role_to_network_mapping(role: str) -> None:
    expected = CONTRACT.ROLE_NETWORK_MODES[role]
    wrong = "offline" if expected == "loopback" else "loopback"
    request = _request(role, expected)
    request["network"] = {
        "mode": wrong,
        "tcp_ports": [] if wrong == "offline" else [18080],
    }
    request["policy"]["profile"] = (
        "offline-build-v1" if wrong == "offline" else "loopback-build-v1"
    )
    with pytest.raises(ValueError, match="role and network"):
        CONTRACT.validate_request(_roundtrip(request))


def test_request_rejects_replay_nonce_and_signed64_drift() -> None:
    request = _request()
    request["replay"]["nonce"] = "not-a-nonce"
    with pytest.raises(ValueError, match="nonce"):
        CONTRACT.validate_request(request)

    request = _request()
    request["replay"]["run_id"] = str(CONTRACT.MAX_SIGNED_64 + 1)
    with pytest.raises(ValueError, match="signed-64-bit"):
        CONTRACT.validate_request(request)


def test_request_rejects_port_and_network_profile_drift() -> None:
    request = _request(network_mode="loopback")
    request["network"]["tcp_ports"] = [18081, 18080]
    with pytest.raises(ValueError, match="sorted and unique"):
        CONTRACT.validate_request(request)

    request = _request()
    request["network"]["tcp_ports"] = [18080]
    with pytest.raises(ValueError, match="mode and port"):
        CONTRACT.validate_request(request)


def test_request_rejects_fd_role_or_number_drift() -> None:
    request = _request()
    request["fds"][0]["fd"] = 4
    with pytest.raises(ValueError, match="FD policy"):
        CONTRACT.validate_request(request)

    request = _request()
    request["fds"][0]["role"] = "host-root"
    with pytest.raises(ValueError, match="FD roles"):
        CONTRACT.validate_request(request)


@pytest.mark.parametrize(
    "section, field, value",
    (
        ("fds", "fd", 3.0),
        ("mounts", "source_fd", 3.0),
        ("mounts", "writable", 0),
    ),
)
def test_json_roundtrip_rejects_fd_and_mount_scalar_aliases(
    section: str, field: str, value: Any
) -> None:
    request = _request()
    request[section][0][field] = value
    with pytest.raises(ValueError):
        CONTRACT.validate_request(_roundtrip(request))


def test_json_roundtrip_rejects_float_port_alias() -> None:
    request = _request("nexus-cross-lane", "loopback")
    request["network"]["tcp_ports"] = [18080.0]
    with pytest.raises(ValueError, match="ports"):
        CONTRACT.validate_request(_roundtrip(request))


def test_request_rejects_writable_or_nonrecursive_source_mount() -> None:
    request = _request()
    source = next(item for item in request["mounts"] if item["role"] == "source-a")
    source["writable"] = True
    with pytest.raises(ValueError, match="mount policy"):
        CONTRACT.validate_request(request)

    request = _request()
    source = next(item for item in request["mounts"] if item["role"] == "source-a")
    source["recursive"] = False
    with pytest.raises(ValueError, match="mount policy"):
        CONTRACT.validate_request(request)


def test_request_rejects_policy_arch_landlock_or_signal_drift() -> None:
    request = _request()
    request["policy"]["audit_arch"] = "0xc00000b7"
    with pytest.raises(ValueError, match="policy is not closed"):
        CONTRACT.validate_request(request)

    request = _request()
    request["policy"]["landlock_abi_minimum"] = 5
    with pytest.raises(ValueError, match="policy is not closed"):
        CONTRACT.validate_request(request)

    request = _request()
    request["policy"]["helper_signals_allowed"] = True
    with pytest.raises(ValueError, match="policy is not closed"):
        CONTRACT.validate_request(request)


def test_request_rejects_missing_or_noncanonical_input_bindings() -> None:
    request = _request()
    request["input_bindings"] = [
        item
        for item in request["input_bindings"]
        if item["kind"] != "toolchain-tree"
    ]
    with pytest.raises(ValueError, match="incomplete"):
        CONTRACT.validate_request(request)

    request = _request()
    request["input_bindings"].reverse()
    with pytest.raises(ValueError, match="noncanonical"):
        CONTRACT.validate_request(request)


@pytest.mark.parametrize(
    "role, mutation",
    (
        (
            "paired-profiles",
            lambda value: value.__setitem__(
                "input_bindings",
                [
                    item
                    for item in value["input_bindings"]
                    if not (
                        item["kind"] == "source-manifest"
                        and item["role"] == "source-b"
                    )
                ],
            ),
        ),
        (
            "nightly-fuzz",
            lambda value: value["input_bindings"].append(
                {
                    "kind": "source-manifest",
                    "role": "source-b",
                    "sha256": _digest("source-b"),
                }
            ),
        ),
        (
            "sumeragi-formal",
            lambda value: next(
                item
                for item in value["input_bindings"]
                if item["kind"] == "source-manifest"
            ).update(role="source-shadow"),
        ),
    ),
)
def test_json_roundtrip_rejects_role_inexact_source_bindings(
    role: str, mutation: Any
) -> None:
    request = _request(role, CONTRACT.ROLE_NETWORK_MODES[role])
    mutation(request)
    request["input_bindings"].sort(key=lambda item: (item["kind"], item["role"]))
    with pytest.raises(ValueError, match="source bindings"):
        CONTRACT.validate_request(_roundtrip(request))


@pytest.mark.parametrize("role", CONTRACT.EXECUTION_ROLES)
def test_json_roundtrip_binds_each_source_digest_to_its_mount(role: str) -> None:
    request = _request(role, CONTRACT.ROLE_NETWORK_MODES[role])
    source = next(
        item
        for item in request["input_bindings"]
        if item["kind"] == "source-manifest" and item["role"] == "source-a"
    )
    source["sha256"] = _digest("different-source-a")
    with pytest.raises(ValueError, match="differs from mount identity"):
        CONTRACT.validate_request(_roundtrip(request))


@pytest.mark.parametrize(
    "document, mutation, validator",
    (
        (
            _provision(),
            lambda value: value["helper"].update(elf_machine=[]),
            CONTRACT.inspect_provision_shape,
        ),
        (
            _request(),
            lambda value: value["policy"].update(architecture={}),
            CONTRACT.validate_request,
        ),
        (
            _request(),
            lambda value: value["input_bindings"][0].update(kind=[]),
            CONTRACT.validate_request,
        ),
        (
            _entry(),
            lambda value: value["kernel"]["seccomp"].update(architecture=[]),
            CONTRACT.inspect_entry_shape,
        ),
    ),
)
def test_json_roundtrip_turns_unhashable_membership_inputs_into_value_error(
    document: Dict[str, Any], mutation: Any, validator: Any
) -> None:
    mutation(document)
    with pytest.raises(ValueError):
        validator(_roundtrip(document))


@pytest.mark.parametrize(
    "path",
    (
        "//opt/iroha/executor-v1",
        "/opt/iroha\nexecutor-v1",
        "/opt/iroha\x7fexecutor-v1",
        "/opt/" + chr(0xD800),
        "/" + "a" * CONTRACT.MAX_PATH_BYTES,
    ),
)
def test_json_roundtrip_rejects_noncanonical_control_or_oversized_paths(
    path: str,
) -> None:
    request = _request()
    request["command"]["entrypoint"] = path
    with pytest.raises(ValueError, match="bounded, control-free"):
        CONTRACT.validate_request(_roundtrip(request))


def test_json_roundtrip_rejects_double_slash_provision_rootfs_path() -> None:
    provision = _provision()
    provision["installation"]["rootfs_path"] = "//provisioned/rootfs"
    with pytest.raises(ValueError, match="bounded, control-free"):
        CONTRACT.inspect_provision_shape(_roundtrip(provision))


def test_entry_shape_binds_scopes_namespaces_fds_and_pid1_but_is_rejected() -> None:
    entry = _entry()
    assert CONTRACT.inspect_entry_shape(entry) == entry
    _blocked(CONTRACT.validate_entry, entry)


@pytest.mark.parametrize("role", CONTRACT.EXECUTION_ROLES)
def test_json_roundtrip_entry_closes_role_to_network_mapping(role: str) -> None:
    expected = CONTRACT.ROLE_NETWORK_MODES[role]
    assert CONTRACT.inspect_entry_shape(_roundtrip(_entry(role, expected)))

    wrong = "offline" if expected == "loopback" else "loopback"
    entry = _entry(role, wrong)
    with pytest.raises(ValueError, match="role and network"):
        CONTRACT.inspect_entry_shape(_roundtrip(entry))


@pytest.mark.parametrize(
    "mutation, message",
    (
        (
            lambda value: value["kernel"]["landlock"].update(scoped=["signal"]),
            "Landlock policy",
        ),
        (
            lambda value: value["namespaces"]["user"].update(setgroups="allow"),
            "user namespace",
        ),
        (
            lambda value: value["fds"].update(workload=[0, 1, 2, 3, 4]),
            "descriptor table",
        ),
        (
            lambda value: value["lifecycle"].update(subreaper=False),
            "PID1 lifecycle",
        ),
        (
            lambda value: value["network"].update(interfaces=["eth0", "lo"]),
            "network namespace inventory",
        ),
    ),
)
def test_entry_shape_rejects_kernel_claim_mutations(
    mutation: Any, message: str
) -> None:
    entry = _entry()
    mutation(entry)
    with pytest.raises(ValueError, match=message):
        CONTRACT.inspect_entry_shape(entry)


@pytest.mark.parametrize(
    "section, field, value",
    (
        ("kernel.seccomp", "mode", 2.0),
        ("fds", "close_range_unshare", 1),
        ("fds", "entry_fd", 3.0),
        ("lifecycle", "helper_signals_sent", False),
        ("lifecycle", "supervisor_pid", True),
    ),
)
def test_json_roundtrip_rejects_entry_scalar_aliases(
    section: str, field: str, value: Any
) -> None:
    entry = _entry()
    target: Dict[str, Any] = entry
    for component in section.split("."):
        target = target[component]
    target[field] = value
    with pytest.raises(ValueError):
        CONTRACT.inspect_entry_shape(_roundtrip(entry))


def test_terminal_requires_natural_exit_zero_descendants_and_no_helper_signal() -> None:
    terminal = _terminal()
    assert CONTRACT.inspect_terminal_shape(terminal) == terminal
    _blocked(CONTRACT.validate_terminal, terminal)

    for field, value in (
        ("descendants_remaining", 1),
        ("helper_signals_sent", 1),
        ("waitid_echild", False),
    ):
        mutated = _terminal()
        mutated["lifecycle"][field] = value
        with pytest.raises(ValueError, match="zero-descendant"):
            CONTRACT.inspect_terminal_shape(mutated)


def test_terminal_rejects_signaled_workload() -> None:
    terminal = _terminal()
    terminal["workload"] = {"exit_code": None, "exit_kind": "signal", "signal": 9}
    with pytest.raises(ValueError, match="naturally"):
        CONTRACT.inspect_terminal_shape(terminal)


@pytest.mark.parametrize(
    "field, value",
    (
        ("descendants_remaining", False),
        ("helper_signals_sent", 0.0),
        ("proc_pids", [True]),
    ),
)
def test_json_roundtrip_rejects_terminal_scalar_aliases(
    field: str, value: Any
) -> None:
    terminal = _terminal()
    terminal["lifecycle"][field] = value
    with pytest.raises(ValueError):
        CONTRACT.inspect_terminal_shape(_roundtrip(terminal))


@pytest.mark.parametrize(
    "document, mutation, validator",
    (
        (
            _provision(),
            lambda value: value.update(schema_version=True),
            CONTRACT.inspect_provision_shape,
        ),
        (
            _request(),
            lambda value: value.update(schema_version=1.0),
            CONTRACT.validate_request,
        ),
        (
            _entry(),
            lambda value: value["namespaces"]["pid"].update(inode=True),
            CONTRACT.inspect_entry_shape,
        ),
        (
            _terminal(),
            lambda value: value["workload"].update(exit_code=False),
            CONTRACT.inspect_terminal_shape,
        ),
        (
            _seal(),
            lambda value: value["entry"].update(bytes=True),
            CONTRACT.inspect_execution_seal_shape,
        ),
    ),
)
def test_json_roundtrip_rejects_shape_wide_numeric_aliases(
    document: Dict[str, Any], mutation: Any, validator: Any
) -> None:
    mutation(document)
    with pytest.raises(ValueError):
        validator(_roundtrip(document))


def test_execution_seal_binds_distinct_artifacts_but_is_non_authoritative() -> None:
    seal = _seal()
    assert CONTRACT.inspect_execution_seal_shape(seal) == seal
    _blocked(CONTRACT.validate_execution_seal, seal)

    seal["terminal"]["artifact_id"] = seal["entry"]["artifact_id"]
    with pytest.raises(ValueError, match="distinct"):
        CONTRACT.inspect_execution_seal_shape(seal)


def test_provision_entry_terminal_and_seal_cannot_compose_authority() -> None:
    records = (_provision(), _entry(), _terminal(), _seal())
    with pytest.raises(CONTRACT.KernelIsolationUnavailable) as error:
        CONTRACT.authorize_execution(*records)
    assert str(error.value) == CONTRACT.KERNEL_BLOCKER


def test_qualified_checked_record_uses_the_exact_kernel_blocker() -> None:
    qualified = deepcopy(CONTRACT.PENDING_QUALIFICATION)
    qualified["qualification"] = "qualified"
    _blocked(CONTRACT.validate_qualification, qualified)


def test_canonical_request_digest_changes_for_nonce_role_port_fd_mount_or_policy() -> None:
    base = _request(network_mode="loopback")
    base_digest = hashlib.sha256(CONTRACT.canonical_json_bytes(base)).hexdigest()
    mutations = []
    for label in ("nonce", "role", "port", "fd", "mount", "policy"):
        value = deepcopy(base)
        if label == "nonce":
            value["replay"]["nonce"] = _digest("different-nonce")
        elif label == "role":
            value["role"] = "nexus-cross-lane"
            value["fds"] = _fd_records(value["role"])
            value["mounts"] = _mount_records(value["role"])
        elif label == "port":
            value["network"]["tcp_ports"].append(18082)
        elif label == "fd":
            value["fds"][0]["fd"] = 99
        elif label == "mount":
            value["mounts"][0]["writable"] = True
        else:
            value["policy"]["policy_sha256"] = _digest("different-policy")
        mutations.append(
            hashlib.sha256(CONTRACT.canonical_json_bytes(value)).hexdigest()
        )
    assert len(set(mutations)) == len(mutations)
    assert base_digest not in mutations


def test_pending_file_has_no_non_null_provision_leaf() -> None:
    document = json.loads(
        (ROOT / "ci/linux_isolation_qualification.json").read_text(encoding="utf-8")
    )
    for section in ("bootstrap", "helper", "integration", "policy", "review", "rootfs"):
        assert set(document[section].values()) == {None}
