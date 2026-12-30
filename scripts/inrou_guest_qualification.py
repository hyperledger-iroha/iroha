#!/usr/bin/env python3
"""Qualify real Inrou guests through stock validators on this Linux/KVM host.

This is the only guest qualification. `cargo xtask inrou-guest-qualification` and the full
SoraCloud readiness profile run this file. It starts the disposable four-validator network of
`taira_devnet.py`, so the signed deployment, artifact preseed, placement and routed health checks
are the ones an operator uses, and every guest is launched by an unmodified `iroha3d_taira`.

`taira_devnet.py up` proves the signed deployment, four distinct routed replicas and one graceful
validator restart. This file then examines the running workers from the host and from inside each
guest, kills one validator without warning, alters a guest image that this validator had unpacked,
and proves that nothing is left after teardown. A validator that must be killed because it does not
stop in time fails the run, both in the graceful restart and in the final stop. The evidence file is
written only after every step has passed.

The first Ctrl-C, SIGTERM or SIGHUP ends the run and stops the network. During a teardown a signal
changes nothing: the teardown finishes and the command reports its result.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import http.client
import json
import math
import os
from pathlib import Path
import re
import shlex
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
from typing import Any, Callable, Iterable, NoReturn, Sequence

if sys.version_info < (3, 11):
    sys.exit("Inrou guest qualification failed: it requires Python 3.11 or newer")

import taira_devnet as devnet  # noqa: E402


EVIDENCE_SCHEMA_VERSION = 1
GUEST_ASSETS_FILE = "guest-assets.json"
WORKER_PROCESSES = 4
WORKER_NAME = re.compile(r"worker-([0-3])-[0-9a-f]{64}")
FIREWALL_CHAIN = re.compile(r"\bIROHA_INROU_S([0-9]+)_V[0-9]+\b")
# Host limits of one worker: the admitted guest resources plus the fixed cost of its VMM.
# `SORA_INROU_VMM_*_OVERHEAD_*_V1` and `inrou_cgroup.rs` own these numbers.
VMM_CPU_OVERHEAD_MILLIS = 250
VMM_MEMORY_OVERHEAD_BYTES = 256 * 1024 * 1024
WORKER_PIDS_MAX = 96
WORKER_IO_BYTES_PER_SECOND = 64 * 1024 * 1024
WORKER_IO_OPERATIONS_PER_SECOND = 1_024
CPU_PERIOD_MICROS = 100_000
GUEST_SERVICE_ID = 1_000
GUEST_SSH_UNITS = ["ssh.service", "ssh.socket", "sshd.service", "sshd.socket"]
GUEST_HARDENING_MARKER = (
    "inrou-guest-hardening-v1\n"
    "root-password-locked=1\n"
    "root-shell-nologin=1\n"
    "ssh-units-masked=1\n"
)
UNPRIVILEGED_ID = 65_534
CRASH_EXIT_SECONDS = 10.0
ORPHAN_KILL_SECONDS = 30.0
RECLAIM_SECONDS = 60.0
LISTING_SECONDS = 30.0
# The daemon unpacks the authenticated guest images here for each launch of a replica.
GUEST_KERNEL = Path(devnet.INROU_CANARY_GUEST_ISA) / "vmlinux"
UNPACKED_GUEST_KERNEL = Path("inrou_bundle") / "inrou" / GUEST_KERNEL
# The daemon writes the identity of each launch here for cloud-init in the guest.
LAUNCH_METADATA = Path("inrou_cloud_init") / "meta-data"
LAUNCH_ID = re.compile(r"^instance-id: inrou-([0-9a-f]{32})$", re.MULTILINE)
RESPONSE_MAX_BYTES = 64 * 1024
ISOLATED_NAMESPACES = ("cgroup", "ipc", "mnt", "net", "pid", "uts")
CONNECT_PROBE = (
    "import socket, sys\n"
    "try:\n"
    "    socket.create_connection((sys.argv[1], int(sys.argv[2])), 3).close()\n"
    "except OSError:\n"
    "    sys.exit(7)\n"
)
CONNECT_REFUSED = 7


def fail(message: str) -> NoReturn:
    """Stop the qualification with one operator-facing reason."""

    raise devnet.DevnetError(message)


def require(actual: object, expected: object, what: str) -> None:
    """Require one exact observed value."""

    if type(actual) is not type(expected) or actual != expected:
        fail(f"{what} is {actual!r}, expected {expected!r}")


@dataclass(frozen=True)
class Host:
    """Kernel interfaces of the qualifying host."""

    proc: Path = Path("/proc")
    workers: Path = Path("/sys/fs/cgroup/iroha-inrou-v1")
    block_devices: Path = Path("/sys/dev/block")

    def text(self, path: Path) -> str:
        """Read one small kernel text file, whatever bytes a process put into its name."""

        try:
            return path.read_text(encoding="ascii", errors="surrogateescape")
        except OSError as error:
            fail(f"cannot read {path}: {error}")

    def status(self, pid: int) -> dict[str, str]:
        """Read the kernel's status fields of one process."""

        fields: dict[str, str] = {}
        for line in self.text(self.proc / str(pid) / "status").splitlines():
            name, separator, value = line.partition(":")
            if separator:
                fields[name] = value.strip()
        return fields

    def namespace(self, pid: int, name: str) -> str:
        """Identify one namespace of one process."""

        try:
            return os.readlink(self.proc / str(pid) / "ns" / name)
        except OSError as error:
            fail(f"cannot identify the {name} namespace of process {pid}: {error}")

    def executable(self, pid: int) -> tuple[int, int]:
        """Identify the program that one process runs."""

        try:
            metadata = os.stat(self.proc / str(pid) / "exe")
        except OSError as error:
            fail(f"cannot identify the program of process {pid}: {error}")
        return metadata.st_dev, metadata.st_ino

    def slot_processes(self, slot: int) -> list[int]:
        """Find every process with any uid or gid of one owner slot."""

        identity = str(devnet.TAIRA_INROU_IDENTITY_BASE + slot)
        found = []
        for entry in self.proc.iterdir():
            if not entry.name.isdigit():
                continue
            try:
                status = (entry / "status").read_text(encoding="ascii", errors="surrogateescape")
            except (FileNotFoundError, ProcessLookupError):
                continue
            except OSError as error:
                fail(f"cannot inspect process {entry.name}: {error}")
            for line in status.splitlines():
                name, _, value = line.partition(":")
                if name in ("Uid", "Gid") and identity in value.split():
                    found.append(int(entry.name))
                    break
        return sorted(found)

    def slot_workers(self, slot: int) -> list[Path]:
        """List the worker cgroups of one owner slot, refusing foreign entries."""

        try:
            entries = [entry for entry in self.workers.iterdir() if entry.is_dir()]
        except FileNotFoundError:
            return []
        except OSError as error:
            fail(f"cannot list Inrou worker cgroups: {error}")
        found = []
        for entry in entries:
            name = WORKER_NAME.fullmatch(entry.name)
            if name is None:
                fail(f"{self.workers} contains a cgroup that is not an Inrou worker: {entry.name}")
            if int(name[1]) == slot:
                found.append(entry)
        return found

    def file_devices(self, pid: int) -> set[tuple[int, int]]:
        """Find the file system device of every regular file that one process has open or mapped."""

        found = set()
        try:
            for descriptor in (self.proc / str(pid) / "fd").iterdir():
                try:
                    metadata = os.stat(descriptor)
                except FileNotFoundError:
                    continue
                if stat.S_ISREG(metadata.st_mode):
                    found.add((os.major(metadata.st_dev), os.minor(metadata.st_dev)))
        except OSError as error:
            fail(f"cannot list the open files of process {pid}: {error}")
        for line in self.text(self.proc / str(pid) / "maps").splitlines():
            major, _, minor = line.split()[3].partition(":")
            found.add((int(major, 16), int(minor, 16)))
        # Major 0 holds memory and kernel files. The daemon refuses a disk image on such a device.
        return {device for device in found if device[0] != 0}

    def whole_device(self, device: tuple[int, int]) -> str:
        """Name the disk of one file system device, because the kernel limits no partition."""

        entry = self.block_devices / f"{device[0]}:{device[1]}"
        try:
            path = entry.resolve(strict=True)
        except OSError as error:
            fail(f"cannot identify block device {device[0]}:{device[1]}: {error}")
        if (path / "partition").exists():
            path = path.parent
        return self.text(path / "dev").strip()

    def members(self, worker: Path) -> list[int]:
        """List the processes of one worker cgroup."""

        return sorted(int(pid) for pid in self.text(worker / "cgroup.procs").split())


@dataclass(frozen=True)
class Resources:
    """Admitted resources of the deployed canary."""

    cpu_millis: int
    memory_bytes: int
    ephemeral_storage_bytes: int
    max_open_files_per_process: int
    max_tasks: int

    @classmethod
    def from_stage(cls, stage: Path) -> Resources:
        """Read the resources from the exact signed container manifest."""

        path = stage / devnet.INROU_STAGE_CONTAINER_FILE
        try:
            manifest = devnet.json_loads_no_duplicates(
                devnet.read_stable_bytes(
                    path, limit=devnet.MAX_BUNDLE_TEXT_BYTES, label="container manifest"
                )
            )
            fields = manifest["resources"]
            values = {name: fields[name] for name in cls.__dataclass_fields__}
        except (KeyError, TypeError, ValueError) as error:
            fail(f"cannot read the admitted resources from {path}: {error!r}")
        if any(type(value) is not int or value <= 0 for value in values.values()):
            fail(f"{path} admits a non-positive resource limit")
        return cls(**values)

    def host_limits(self) -> dict[str, str]:
        """Return the exact host cgroup limits of one worker."""

        quota = math.ceil(
            (self.cpu_millis + VMM_CPU_OVERHEAD_MILLIS) * CPU_PERIOD_MICROS / 1_000
        )
        return {
            "cpu.max": f"{quota} {CPU_PERIOD_MICROS}",
            "memory.max": str(self.memory_bytes + VMM_MEMORY_OVERHEAD_BYTES),
            "memory.oom.group": "1",
            "memory.swap.max": "0",
            "pids.max": str(WORKER_PIDS_MAX),
        }


def require_io_limits(text: str) -> list[str]:
    """Require the same bandwidth ceiling on every limited device and name the devices."""

    expected = {
        "rbps": str(WORKER_IO_BYTES_PER_SECOND),
        "wbps": str(WORKER_IO_BYTES_PER_SECOND),
        "riops": str(WORKER_IO_OPERATIONS_PER_SECOND),
        "wiops": str(WORKER_IO_OPERATIONS_PER_SECOND),
    }
    devices = []
    for row in text.splitlines():
        device, *limits = row.split()
        observed = dict(limit.partition("=")[::2] for limit in limits)
        require(observed, expected, f"worker io.max of device {device}")
        devices.append(device)
    if not devices:
        fail("worker io.max limits no backing device")
    return sorted(devices)


def require_no_routes(host: Host, pid: int) -> None:
    """Require a network namespace whose only interface is its own loopback."""

    network = host.proc / str(pid) / "net"
    interfaces = [
        line.partition(":")[0].strip()
        for line in host.text(network / "dev").splitlines()
        if ":" in line
    ]
    require(interfaces, ["lo"], "worker network interfaces")
    require(host.text(network / "route").splitlines()[1:], [], "worker IPv4 routes")
    try:
        rows = (network / "ipv6_route").read_text(encoding="ascii").splitlines()
    except FileNotFoundError:
        rows = []
    foreign = [row for row in rows if row.split()[-1] != "lo"]
    require(foreign, [], "worker IPv6 routes")


def connects(
    run: Callable[..., subprocess.CompletedProcess[Any]],
    address: tuple[str, int],
    *,
    namespace_of: int | None = None,
    identity: int | None = None,
) -> bool:
    """Try one TCP connection from another network namespace or as another user."""

    command = [sys.executable, "-I", "-c", CONNECT_PROBE, address[0], str(address[1])]
    if namespace_of is not None:
        command = ["/usr/bin/nsenter", f"--net=/proc/{namespace_of}/ns/net", "--", *command]
    credentials: dict[str, Any] = {}
    if identity is not None:
        credentials = {"user": identity, "group": identity, "extra_groups": []}
    try:
        code = run(command, timeout=15, check=False, cwd="/", **credentials).returncode
    except (OSError, subprocess.SubprocessError) as error:
        fail(f"cannot probe {address[0]}:{address[1]}: {error}")
    if code not in (0, CONNECT_REFUSED):
        fail(f"the connection probe to {address[0]}:{address[1]} failed with status {code}")
    return code == 0


def require_firewall(rules: Sequence[str], slot: int, port: int) -> None:
    """Require the installed chain that closes one worker listener to every user but root."""

    chain = f"IROHA_INROU_S{slot}_V1"
    for rule in (
        f"-N {chain}",
        f"-A OUTPUT -j {chain}",
        f"-A {chain} -d 127.0.0.1/32 -o lo -p tcp -m tcp --dport {port} "
        "-m owner ! --uid-owner 0 -j REJECT --reject-with tcp-reset",
    ):
        if rule not in rules:
            fail(f"the running guest of slot {slot} has no filter rule `{rule}`")


def observe_worker(
    host: Host, slot: int, daemon: dict[str, object], resources: Resources
) -> dict[str, Any]:
    """Examine one live worker from the host and require its complete isolation."""

    workers = host.slot_workers(slot)
    if len(workers) != 1:
        fail(f"slot {slot} has {len(workers)} worker cgroups, expected one")
    [worker] = workers
    members = host.members(worker)
    if len(members) != WORKER_PROCESSES:
        fail(f"slot {slot} runs processes {members}, expected exactly {WORKER_PROCESSES}")
    for pid in members:
        lines = host.text(host.proc / str(pid) / "cgroup").splitlines()
        require(lines, [f"0::/{host.workers.name}/{worker.name}"], f"cgroup of process {pid}")

    supervisor = daemon["pid"]
    assert isinstance(supervisor, int)
    program = (daemon["executable_device"], daemon["executable_inode"])
    watchdogs = [pid for pid in members if host.executable(pid) == program]
    if len(watchdogs) != 1:
        fail(f"slot {slot} has {len(watchdogs)} stock daemon watchdogs, expected one")
    [watchdog] = watchdogs
    require(host.status(watchdog).get("PPid"), str(supervisor), "watchdog parent")

    identity = devnet.TAIRA_INROU_IDENTITY_BASE + slot
    guests = [pid for pid in members if host.status(pid).get("Uid", "").split() == [str(identity)] * 4]
    if len(guests) != 1:
        fail(f"slot {slot} has {len(guests)} processes with uid {identity}, expected its VMM only")
    [guest] = guests
    require(host.slot_processes(slot), [guest], f"processes with the identity of slot {slot}")
    status = host.status(guest)
    require(status.get("Gid", "").split(), [str(identity)] * 4, "VMM gid")
    for name in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb"):
        require(set(status.get(name, "missing")), {"0"}, f"VMM {name}")
    require(status.get("NoNewPrivs"), "1", "VMM NoNewPrivs")
    require(status.get("Seccomp"), "2", "VMM seccomp mode")
    namespaces = {name: host.namespace(guest, name) for name in ISOLATED_NAMESPACES}
    for name, namespace in namespaces.items():
        if namespace == host.namespace(supervisor, name):
            fail(f"slot {slot} shares the validator's {name} namespace")
    require_no_routes(host, guest)

    limits = {
        name: host.text(worker / name).strip() for name in resources.host_limits()
    }
    require(limits, resources.host_limits(), f"host limits of slot {slot}")
    # A VMM that is refused a thread aborts, and its guest with it.
    refused = dict(line.split() for line in host.text(worker / "pids.events").splitlines())
    require(refused.get("max"), "0", f"threads that the kernel refused to slot {slot}")
    limited = require_io_limits(host.text(worker / "io.max"))
    used = sorted({host.whole_device(device) for device in host.file_devices(guest)})
    if not used:
        fail(f"the VMM of slot {slot} has no file on a block device, so its I/O limit is unproven")
    unlimited = [device for device in used if device not in limited]
    if unlimited:
        fail(f"slot {slot} has no I/O limit on {unlimited}, which hold files of its VMM")
    return {
        "slot": slot,
        "worker": worker.name,
        "guest_pid": guest,
        "members": members,
        "namespaces": namespaces,
        "limits": limits,
        "limited_devices": limited,
        "used_devices": used,
    }


def require_separate_workers(observations: Sequence[dict[str, Any]]) -> None:
    """Require that no two guests share a namespace, which would connect two tenants."""

    for name in ISOLATED_NAMESPACES:
        namespaces = [row["namespaces"][name] for row in observations]
        if len(set(namespaces)) != len(namespaces):
            fail(f"two guests share one {name} namespace: {namespaces}")


def require_isolated_paths(
    run: Callable[..., subprocess.CompletedProcess[Any]],
    guest: int,
    torii: tuple[str, int],
    listener: tuple[str, int],
) -> None:
    """Prove both directions of isolation against connections that do work for this process."""

    if not connects(run, torii):
        fail(f"the validator does not listen on {torii[0]}:{torii[1]}")
    if connects(run, torii, namespace_of=guest):
        fail("the worker's network reaches a validator port")
    if not connects(run, listener):
        fail(f"the worker listener does not accept its supervisor on {listener[0]}:{listener[1]}")
    if connects(run, listener, identity=UNPRIVILEGED_ID):
        fail("the worker listener accepts a user other than its root supervisor")


def http_address(url: object) -> tuple[str, int]:
    """Parse one exact loopback base URL."""

    match = re.fullmatch(r"http://127\.0\.0\.1:([1-9][0-9]{0,4})/?", str(url))
    if match is None or int(match[1]) > 65_535:
        fail(f"{url!r} is not one IPv4 loopback listener")
    return "127.0.0.1", int(match[1])


def runtime_state(target: Path, peer: int) -> Path:
    """Find the SoraCloud runtime directory of one validator."""

    config = target / f"peer{peer}.toml"
    # A relative directory starts at the network; an absolute one replaces it.
    return target / devnet.section_assignment(config, "soracloud_runtime", "state_dir")


def worker_listener(target: Path, peer: int) -> tuple[str, int]:
    """Find the listener that one validator published for its only healthy replica."""

    listeners = []
    for path in sorted(runtime_state(target, peer).glob("services/*/*/hosted_http_runtime.json")):
        try:
            document = devnet.json_loads_no_duplicates(
                devnet.read_stable_bytes(
                    path, limit=devnet.MAX_BUNDLE_TEXT_BYTES, label="runtime state"
                )
            )
            listeners += [
                replica["listen_base_url"]
                for replica in document["replicas"]
                if replica["listen_base_url"] is not None
            ]
        except (KeyError, TypeError, ValueError) as error:
            fail(f"cannot read the runtime state {path}: {error!r}")
    if len(listeners) != 1:
        fail(f"peer{peer} publishes {len(listeners)} worker listeners, expected one")
    return http_address(listeners[0])


def launch_id(target: Path, peer: int) -> str:
    """Read the identity that one validator gave to the last launch of its only replica."""

    found = list(runtime_state(target, peer).glob(f"services/**/{LAUNCH_METADATA}"))
    if len(found) != 1:
        fail(f"peer{peer} has {len(found)} guest launch records, expected one")
    match = LAUNCH_ID.search(
        devnet.read_stable_bytes(
            found[0], limit=devnet.MAX_BUNDLE_TEXT_BYTES, label="guest launch record"
        ).decode("utf-8", "replace")
    )
    if match is None:
        fail(f"{found[0]} names no launch identity")
    return match[1]


def guest_json(address: tuple[str, int], route: str) -> dict[str, Any]:
    """Read one JSON object from a guest through its validator's own bridge."""

    connection = http.client.HTTPConnection(*address, timeout=15)
    try:
        connection.request("GET", route, headers={"Connection": "close"})
        response = connection.getresponse()
        payload = response.read(RESPONSE_MAX_BYTES + 1)
        if response.status != 200 or len(payload) > RESPONSE_MAX_BYTES:
            fail(f"the guest answered {route} with status {response.status}")
        document = devnet.json_loads_no_duplicates(payload)
    except (OSError, http.client.HTTPException, ValueError) as error:
        fail(f"cannot read {route} from the guest: {error!r}")
    finally:
        connection.close()
    if not isinstance(document, dict):
        fail(f"the guest answered {route} without a JSON object")
    return document


def require_guest_attestation(
    attestation: dict[str, Any],
    health: dict[str, Any],
    resources: Resources,
    port: int,
    launch: str,
) -> None:
    """Compare what the guest kernel applies with the admitted manifest and this launch."""

    expected = {
        "schema_version": 1,
        "replica_slot": health["replica_slot"],
        # The guest root outlives a launch. A guest that kept the files of an earlier launch would
        # run its service with the environment and limits of that launch.
        "launch_id": launch,
        "process": {
            "uid": GUEST_SERVICE_ID,
            "gid": GUEST_SERVICE_ID,
            "supplementary_gids": [],
            "effective_capabilities": "0" * 16,
            "bounding_capabilities": "0" * 16,
            "no_new_privileges": True,
            "open_files_soft": resources.max_open_files_per_process,
            "open_files_hard": resources.max_open_files_per_process,
        },
        "cgroup": {
            "cpu_max": f"{resources.cpu_millis * CPU_PERIOD_MICROS // 1_000} {CPU_PERIOD_MICROS}",
            "memory_max": str(resources.memory_bytes),
            "memory_swap_max": "0",
            "pids_max": str(resources.max_tasks),
        },
        "service_mount": {
            "filesystem": "tmpfs",
            "total_bytes": resources.ephemeral_storage_bytes,
            "uid": GUEST_SERVICE_ID,
            "gid": GUEST_SERVICE_ID,
            "mode": "0700",
            "options": ["nodev", "noexec", "nosuid", "rw"],
        },
        "hardening": {
            "marker": GUEST_HARDENING_MARKER,
            "marker_uid": 0,
            "marker_gid": 0,
            "marker_mode": "0444",
            "root_shell": "/usr/sbin/nologin",
            "service_shell": "/usr/sbin/nologin",
            "masked_units": GUEST_SSH_UNITS,
        },
    }
    observed = dict(attestation)
    ports = observed.pop("listening_tcp_ports", None)
    require(set(observed), set(expected), "guest attestation fields")
    for name, value in expected.items():
        require(observed[name], value, f"guest {name}")
    if not isinstance(ports, list) or port not in ports or 22 in ports:
        fail(f"the guest listens on {ports!r}, expected its service port {port} and no SSH")


def guest_port(stage: Path) -> int:
    """Read the service port from the exact signed service manifest."""

    path = stage / devnet.INROU_STAGE_SERVICE_FILE
    try:
        manifest = devnet.json_loads_no_duplicates(
            devnet.read_stable_bytes(
                path, limit=devnet.MAX_BUNDLE_TEXT_BYTES, label="service manifest"
            )
        )
        port = manifest["route"]["service_port"]
    except (KeyError, TypeError, ValueError) as error:
        fail(f"cannot read the service port from {path}: {error!r}")
    if type(port) is not int or not 0 < port < 65_536:
        fail(f"{path} declares a malformed service port")
    return port


def observe_network(
    host: Host,
    target: Path,
    roots: Sequence[str],
    processes: Sequence[dict[str, object]],
    probe: Callable[..., subprocess.CompletedProcess[Any]],
    run: Callable[..., subprocess.CompletedProcess[Any]],
) -> list[dict[str, Any]]:
    """Examine all four workers from the host and from inside their guests."""

    stage = target / devnet.INROU_STAGE_DIRECTORY
    resources = Resources.from_stage(stage)
    port = guest_port(stage)
    # The final vacancy check reads the same listing. Its result means something only because the
    # chain of every running guest is found in it here.
    rules = firewall_rules(run)

    def observe(peer: int) -> dict[str, Any]:
        worker = observe_worker(host, peer, processes[peer], resources)
        listener = worker_listener(target, peer)
        require_firewall(rules, peer, listener[1])
        require_isolated_paths(probe, worker["guest_pid"], http_address(roots[peer]), listener)
        health = guest_json(listener, "/health")
        attestation = guest_json(listener, "/attestation-v1")
        require_guest_attestation(attestation, health, resources, port, launch_id(target, peer))
        return {**worker, "peer": peer, "health": health, "attestation": attestation}

    observations = [observe(peer) for peer in range(devnet.PEER_COUNT)]
    require_separate_workers(observations)
    replicas = sorted(row["health"]["replica_slot"] for row in observations)
    require(replicas, list(range(1, devnet.PEER_COUNT + 1)), "replica slots of the four hosts")
    return observations


def require_planned_boots(observations: Sequence[dict[str, Any]], restarted: int) -> None:
    """Require that every guest booted only when this run made it boot.

    A guest that died is started again in a new cgroup, so the counters of its cgroup do not show
    why the first one died. The network is new, so the number of boots is known.
    """

    for row in observations:
        planned = 2 if row["peer"] == restarted else 1
        require(row["health"]["boot_sequence"], planned, f"guest boots on peer{row['peer']}")


def require_crash_recovery(
    before: Sequence[dict[str, Any]], after: Sequence[dict[str, Any]], crashed: int
) -> None:
    """Require one durable reboot on the crashed host and no change elsewhere."""

    for old, new in zip(before, after, strict=True):
        peer = old["peer"]
        if peer != crashed:
            require(new["health"], old["health"], f"guest identity on surviving peer{peer}")
            require(new["members"], old["members"], f"worker processes on surviving peer{peer}")
            continue
        durable = ("replica_slot", "app_data_marker_sha256")
        for name in durable:
            require(new["health"][name], old["health"][name], f"durable {name} after the crash")
        require(
            new["health"]["boot_sequence"],
            old["health"]["boot_sequence"] + 1,
            "durable boot sequence after the crash",
        )
        if new["health"]["guest_boot_id_sha256"] == old["health"]["guest_boot_id_sha256"]:
            fail("the crashed host serves the guest that ran before the crash")
        if new["attestation"]["launch_id"] == old["attestation"]["launch_id"]:
            fail("the crashed host repeated the identity of an earlier launch")


def wait_until(condition: Callable[[], bool], seconds: float) -> float | None:
    """Poll one condition and return how long it took, or nothing after the deadline."""

    started = time.monotonic()
    while not condition():
        if time.monotonic() - started >= seconds:
            return None
        time.sleep(0.05)
    return time.monotonic() - started


def crash_validator(
    host: Host, target: Path, peer: int, processes: Sequence[dict[str, object]]
) -> float:
    """Kill one validator without warning and prove that its guest dies with it."""

    descriptor = devnet._bind_taira_process_identity(processes[peer])
    if descriptor is None:
        fail(f"peer{peer} stopped before the crash test")
    try:
        if not devnet._PROCESS_OPS.send_signal(descriptor, signal.SIGKILL):
            fail(f"peer{peer} stopped before the crash test")
        if not devnet._PROCESS_OPS.wait_readable(descriptor, CRASH_EXIT_SECONDS):
            fail(f"peer{peer} survived SIGKILL")
    finally:
        devnet._PROCESS_OPS.close_pidfd(descriptor)

    def empty() -> bool:
        return not host.slot_processes(peer) and not any(
            host.members(worker) for worker in host.slot_workers(peer)
        )

    elapsed = wait_until(empty, ORPHAN_KILL_SECONDS)
    if elapsed is None:
        fail(f"the guest of peer{peer} survived its supervisor for {ORPHAN_KILL_SECONDS:g} s")
    return elapsed


def sha256_file(path: Path) -> str:
    """Hash one file."""

    try:
        with path.open("rb") as stream:
            return hashlib.file_digest(stream, "sha256").hexdigest()
    except OSError as error:
        fail(f"cannot hash {path}: {error}")


def unpacked_guest_kernel(target: Path, peer: int) -> Path:
    """Find the guest kernel that one validator has unpacked for its only replica."""

    found = list(runtime_state(target, peer).glob(f"services/**/{UNPACKED_GUEST_KERNEL}"))
    if len(found) != 1:
        fail(f"peer{peer} has {len(found)} unpacked guest kernels, expected one")
    return found[0]


def alter_unpacked_kernel(target: Path, peer: int) -> dict[str, Any]:
    """Change one byte of the guest kernel that a killed validator has already unpacked."""

    kernel = unpacked_guest_kernel(target, peer)
    signed = sha256_file(
        target / devnet.INROU_STAGE_DIRECTORY / devnet.INROU_STAGE_GUEST_PAYLOAD / GUEST_KERNEL
    )
    require(sha256_file(kernel), signed, "guest kernel that the killed validator had booted")
    try:
        with kernel.open("r+b") as stream:
            offset = os.fstat(stream.fileno()).st_size // 2
            stream.seek(offset)
            [byte] = stream.read(1)
            stream.seek(offset)
            stream.write(bytes([byte ^ 1]))
            stream.flush()
            os.fsync(stream.fileno())
    except (OSError, ValueError) as error:
        fail(f"cannot alter {kernel}: {error}")
    altered = sha256_file(kernel)
    if altered == signed:
        fail(f"{kernel} still has its signed contents after the change")
    return {"offset": offset, "signed_sha256": signed, "altered_sha256": altered}


def require_signed_kernel(target: Path, peer: int, change: dict[str, Any]) -> None:
    """Require that a restarted validator discarded the altered image.

    The daemon trusts no unpacked image. Each launch removes them and writes them again from its
    authenticated store before the VMM starts, so the running guest booted from the signed bytes.
    """

    observed = sha256_file(unpacked_guest_kernel(target, peer))
    require(observed, change["signed_sha256"], "guest kernel after the restart")


def firewall_rules(run: Callable[..., subprocess.CompletedProcess[Any]]) -> list[str]:
    """List the filter rules that mention an Inrou chain."""

    listing = run(["iptables", "-w", "5", "-S"], timeout=LISTING_SECONDS).stdout or ""
    return [line for line in listing.splitlines() if FIREWALL_CHAIN.search(line)]


def slot_remains(
    host: Host, run: Callable[..., subprocess.CompletedProcess[Any]]
) -> dict[int, str]:
    """Describe every Inrou process, cgroup and filter rule on this host by its owner slot."""

    rules: dict[int, list[str]] = {}
    for rule in firewall_rules(run):
        rules.setdefault(int(FIREWALL_CHAIN.search(rule)[1]), []).append(rule)
    found = {}
    for slot in sorted({*rules, *range(devnet.TAIRA_INROU_IDENTITY_SLOTS)}):
        parts = {
            "processes with the identity": host.slot_processes(slot),
            "worker cgroups": [worker.name for worker in host.slot_workers(slot)],
            "filter rules": rules.get(slot, []),
        }
        if any(parts.values()):
            found[slot] = "; ".join(
                f"{name} of slot {slot}: {value}" for name, value in parts.items() if value
            )
    return found


def require_vacant(host: Host, run: Callable[..., subprocess.CompletedProcess[Any]]) -> None:
    """Require that no Inrou process, cgroup or filter rule exists on this host."""

    if remains := slot_remains(host, run):
        fail(f"this host still has {'; '.join(remains.values())}")


def reclaim_command(iroha: Path | str, slot: int) -> list[str]:
    """Build the command that releases what a dead validator left in one owner slot.

    It takes the slot's lock first. A validator holds that lock while it checks its host at startup
    and while it has a guest, so the slot of a live guest is refused. A validator without a guest
    does not hold it: the command then finds nothing to release, but a guest that this validator
    launches at the same moment fails.
    """

    return [str(iroha), "taira", "stopped-owner-maintenance", "--dead-owner-slot", str(slot)]


def reclaim_advice(iroha: Path | str, slots: Iterable[int]) -> str:
    """Name the exact commands that release dead owner slots."""

    commands = " && ".join(shlex.join(reclaim_command(iroha, slot)) for slot in slots)
    return f"If their validators are dead, run as root: {commands}"


def compiled_cli(target_dir: Path) -> Path | None:
    """Find the CLI that the qualification build of this checkout produced, if there is one."""

    found = list(target_dir.glob(f"*/{devnet.TAIRA_BUILD_PROFILE}/iroha"))
    return found[0] if len(found) == 1 else None


def reclaim_dead_owners(
    host: Host, target_dir: Path, run: Callable[..., subprocess.CompletedProcess[Any]]
) -> None:
    """After a failure release what dead validators left behind, and say what is still there.

    The host was vacant before this run, so everything found here belongs to it. A problem is
    reported and never raised, because the caller is about to raise the first failure.
    """

    try:
        remains = slot_remains(host, run)
        if not remains:
            return
        iroha = compiled_cli(target_dir)
        for slot in remains if iroha is not None else ():
            try:
                run(reclaim_command(iroha, slot), timeout=RECLAIM_SECONDS)
                print(f"Released owner slot {slot} of a dead validator.", file=sys.stderr)
            except devnet.DevnetError as error:
                print(f"warning: could not release owner slot {slot}: {error}", file=sys.stderr)
        remains = slot_remains(host, run)
        if remains:
            print(
                f"This host still has {'; '.join(remains.values())}. "
                f"{reclaim_advice(iroha or 'iroha', remains)}",
                file=sys.stderr,
            )
        else:
            print("No Inrou process, cgroup or filter rule is left on this host.", file=sys.stderr)
    except devnet.DevnetError as error:
        print(f"warning: cannot tell what is left on this host: {error}", file=sys.stderr)


def require_unused_host(
    host: Host,
    root: Path,
    target_dir: Path,
    run: Callable[..., subprocess.CompletedProcess[Any]],
) -> None:
    """Refuse to start beside anything that hosts guests here, or to replace a running network."""

    down = f"python3 scripts/taira_devnet.py --dir {shlex.quote(str(root))} down"
    if remains := slot_remains(host, run):
        fail(
            f"this host already has {'; '.join(remains.values())}. Another validator may host "
            f"guests here. If it is a running network of this tool, run: {down}. "
            f"{reclaim_advice(compiled_cli(target_dir) or 'iroha', remains)}"
        )
    target = devnet.network_dir(root)
    processes = devnet._matching_taira_processes(target)
    if running := sorted(pid for pids in processes.values() for pid in pids):
        fail(f"the network in {target} still runs as processes {running}. Stop it first: {down}")


def write_evidence(path: Path, evidence: dict[str, Any]) -> None:
    """Publish the finished evidence once, readable only by its owner."""

    payload = json.dumps(evidence, ensure_ascii=True, indent=2, sort_keys=True) + "\n"
    descriptor, staged = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        with os.fdopen(descriptor, "w", encoding="ascii") as stream:
            stream.write(payload)
            stream.flush()
            os.fsync(stream.fileno())
    except OSError as error:
        os.unlink(staged)
        # The pass is complete and took many minutes, so keep what it proved.
        print(payload)
        fail(f"cannot write the evidence printed above to {path.parent}: {error}")
    try:
        os.link(staged, path)
    except FileExistsError:
        os.unlink(staged)
        fail(f"evidence appeared at {path} during the qualification")
    except OSError as error:
        fail(f"cannot publish the evidence at {path}: {error}. It is kept in {staged}")
    os.unlink(staged)


def guest_images(directory: Path) -> tuple[Path, Path, Path]:
    """Resolve the three images that the asset preparer published last."""

    marker = directory / GUEST_ASSETS_FILE
    try:
        assets = devnet.json_loads_no_duplicates(
            devnet.read_stable_bytes(marker, limit=4_096, label="guest asset record")
        )
    except (TypeError, ValueError) as error:
        fail(f"cannot read {marker}: {error}")
    names = ("kernel", "rootfs", "initrd")
    if (
        not isinstance(assets, dict)
        or set(assets) != {"schema_version", "guest_isa", *names}
        or assets["schema_version"] != 1
        or any(Path(str(assets[name])).name != assets[name] for name in names)
    ):
        fail(f"{marker} is not one guest asset record of the current version")
    require(assets["guest_isa"], devnet.INROU_CANARY_GUEST_ISA, "prepared guest ISA")
    kernel, rootfs, initrd = (directory / assets[name] for name in names)
    return kernel, rootfs, initrd


def prepare_guest_assets(directory: Path, run: devnet.Runner) -> None:
    """Prepare the pinned guest images, which downloads several hundred megabytes."""

    preparer = devnet.REPO_ROOT / "scripts/ci/prepare_inrou_portable_guest_assets.py"
    run([sys.executable, str(preparer), "--output-dir", str(directory)], capture_output=False)


def build_workspace(
    up: argparse.Namespace, assets: Path, destination: Path, run: devnet.Runner
) -> None:
    """Let the compiled CLI create the one canonical canary workspace."""

    kernel, rootfs, initrd = guest_images(assets)
    binaries, _ = devnet.binary_paths(up, run)
    command = [str(binaries["iroha"]), "taira", "inrou-workspace", "--json"]
    command += ["--kernel", str(kernel), "--rootfs", str(rootfs), "--initrd", str(initrd)]
    run([*command, "--output-dir", str(destination)], cwd=devnet.REPO_ROOT, timeout=900)


def restart_crashed_validator(
    target: Path,
    roots: Sequence[str],
    peer: int,
    processes: Sequence[dict[str, object]],
    toolchain: dict[str, dict[str, Any]],
    height: int,
    timeout: float,
    run: devnet.Runner,
    request: devnet.Request,
) -> tuple[dict[str, object], ...]:
    """Start the killed validator again with the generated scripts only."""

    # The generated stop script is the one owner of a record left by a dead validator.
    run(
        ["/bin/bash", str(target / "stop.sh"), "--peer-index", str(peer)],
        cwd=target,
        timeout=devnet.STOP_PEER_TIMEOUT_SECONDS,
    )
    environment = {
        **os.environ,
        "IROHAD_BIN": str(toolchain["iroha3d_taira"]["path"]),
        "IROHA_CLI": str(toolchain["iroha"]["path"]),
    }
    current = devnet.start_peer_after_restart(target, peer, processes, environment, run)
    devnet.wait_for_cluster(roots, timeout, request, minimum_height=height)
    return current


def qualify(
    args: argparse.Namespace,
    *,
    host: Host = Host(),
    run: devnet.Runner = devnet.run_command,
    probe: Callable[..., subprocess.CompletedProcess[Any]] = subprocess.run,
    request: devnet.Request = devnet.http_request,
) -> dict[str, Any]:
    """Run every qualification step and return the evidence of a complete pass."""

    started = time.time_ns() // 1_000_000
    devnet.require_inrou_qualification_host()
    root = args.dir
    target_dir = (args.target_dir or root / "cargo-target").expanduser().absolute()
    require_unused_host(host, root, target_dir, run)
    target = devnet.network_dir(root)
    up = devnet.parser().parse_args(
        [
            "--dir", str(root), "up",
            "--timeout-seconds", str(args.timeout_seconds),
            "--inrou-canary-dir", str(args.inrou_canary_dir or root),
            "--keep-failed-network",
        ]
    )
    up.target_dir = target_dir

    report: dict[str, Any] | None = None
    scratch: Path | None = None
    try:
        if args.inrou_canary_dir is None:
            scratch = Path(tempfile.mkdtemp(prefix="iroha-inrou-canary-", dir=root.parent))
            up.inrou_canary_dir = scratch / "workspace"
            build_workspace(up, args.guest_assets_dir, up.inrou_canary_dir, run)
        report = devnet.up(up, run=run, request=request)
        roots = report["torii_roots"]
        restarted = report["inrou_restart"]["peer_index"]

        print("Examining the four running guests...", flush=True)
        processes = devnet.require_running_cohort(target, run)
        before = observe_network(host, target, roots, processes, probe, run)
        require_planned_boots(before, restarted)

        # A different host than the graceful restart, so both paths leave their own evidence.
        victim = (restarted + 1) % devnet.PEER_COUNT
        print(f"Killing peer{victim} to test guest teardown and recovery...", flush=True)
        orphan_seconds = crash_validator(host, target, victim, processes)
        altered = alter_unpacked_kernel(target, victim)
        processes = restart_crashed_validator(
            target,
            roots,
            victim,
            processes,
            report["toolchain"],
            report["inrou_restart"]["height_after"],
            args.timeout_seconds,
            run,
            request,
        )
        routed, _, _ = devnet.run_inrou_check(
            target,
            Path(str(report["toolchain"]["iroha"]["path"])),
            roots[0],
            target / devnet.INROU_STAGE_DIRECTORY,
            args.timeout_seconds,
            report["inrou_canary"],
            run,
        )
        devnet.require_inrou_live_continuity(report["inrou_restart"]["inrou_check"], routed)
        after = observe_network(host, target, roots, processes, probe, run)
        require_crash_recovery(before, after, victim)
        require_signed_kernel(target, victim, altered)

        print("Stopping the network and checking what remains...", flush=True)
        with devnet.signals_ignored():
            stopping = time.monotonic()
            # `down` accepts a validator that had to be killed. This is the proof that none had to.
            devnet.stop_network(root, run, require_graceful=True)
            stop_seconds = time.monotonic() - stopping
            devnet.down(up, run=run)
        require_vacant(host, run)
    except BaseException:
        with devnet.signals_ignored():
            # `up` already stopped, reported and kept a network that it could not finish.
            if report is not None and target.exists():
                devnet.dump_logs(target)
                stopped = devnet.stop_network(root, run, tolerate_failure=True)
                print(
                    f"{'Stopped' if stopped else 'Could not stop'} the failed network. "
                    f"Its files are kept in {target}",
                    file=sys.stderr,
                )
            # A validator that was killed cannot release its owner slot itself.
            reclaim_dead_owners(host, target_dir, run)
        raise
    finally:
        if scratch is not None:
            shutil.rmtree(scratch, ignore_errors=True)
    return {
        "schema_version": EVIDENCE_SCHEMA_VERSION,
        "result": "passed",
        "started_at_unix_ms": started,
        "finished_at_unix_ms": time.time_ns() // 1_000_000,
        "host_kernel": os.uname().release,
        "host_machine": os.uname().machine,
        "source_observation": report["source_observation"],
        "toolchain": report["toolchain"],
        "deployment": report["inrou_canary"],
        "operator_preseed": report["inrou_operator_preseed"],
        "graceful_restart": report["inrou_restart"],
        "workers_before_crash": before,
        "crashed_peer": victim,
        "guest_exit_seconds_after_crash": round(orphan_seconds, 3),
        "guest_kernel_altered_after_crash": altered,
        "routed_check_after_crash": routed,
        "workers_after_crash": after,
        "cohort_stop_seconds": round(stop_seconds, 3),
        "vacant_after_teardown": True,
    }


def parser() -> argparse.ArgumentParser:
    """Build the command line shared by every entry point."""

    result = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    source = result.add_mutually_exclusive_group(required=True)
    source.add_argument(
        "--guest-assets-dir",
        type=Path,
        help=f"directory with the {GUEST_ASSETS_FILE} of prepare_inrou_portable_guest_assets.py",
    )
    source.add_argument(
        "--inrou-canary-dir",
        type=Path,
        help="existing workspace created by `iroha taira inrou-workspace`",
    )
    result.add_argument(
        "--prepare-guest-assets",
        action="store_true",
        help="first download the pinned Debian images and prepare them in --guest-assets-dir",
    )
    result.add_argument(
        "--evidence", type=Path, required=True, help="new file for the evidence of a complete pass"
    )
    result.add_argument(
        "--dir",
        type=Path,
        default=devnet.DEFAULT_DIR,
        help="managed directory of the disposable network; replaces a stopped one, refuses a running one",
    )
    result.add_argument("--target-dir", type=Path, help="Cargo target directory")
    result.add_argument(
        "--timeout-seconds",
        type=float,
        default=devnet.DEFAULT_OPERATION_TIMEOUT_SECONDS,
        help="deadline of each startup, transaction and convergence step",
    )
    return result


def main(argv: Sequence[str] | None = None) -> int:
    """Qualify this host and publish the evidence of a complete pass."""

    args = parser().parse_args(argv)
    if args.prepare_guest_assets and args.guest_assets_dir is None:
        parser().error("--prepare-guest-assets requires --guest-assets-dir")
    # The compiled CLI resolves its image paths from the repository, not from here.
    if args.guest_assets_dir is not None:
        args.guest_assets_dir = args.guest_assets_dir.expanduser().absolute()
    devnet.stop_peers_when_terminated()
    lock: int | None = None
    try:
        # Reject the wrong host and an unusable result path before anything is built.
        devnet.require_inrou_qualification_host()
        evidence = args.evidence.expanduser().absolute()
        if os.path.lexists(evidence) or not evidence.parent.is_dir():
            fail(f"--evidence must name a new file in an existing directory: {evidence}")
        args.dir = devnet.managed_root(args.dir, create=True)
        lock = devnet._acquire_operation_lock(args.dir)
        if args.prepare_guest_assets:
            prepare_guest_assets(args.guest_assets_dir, devnet.run_command)
        write_evidence(evidence, qualify(args))
    except (devnet.DevnetError, subprocess.TimeoutExpired) as error:
        print(f"Inrou guest qualification failed: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("Inrou guest qualification was interrupted", file=sys.stderr)
        return 130
    finally:
        if lock is not None:
            os.close(lock)
    print(f"Inrou guest qualification passed. Evidence: {evidence}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
