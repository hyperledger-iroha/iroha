#!/usr/bin/env python3
"""Qualify real Inrou guests through stock validators on this Linux/KVM host.

This is the only guest qualification. `cargo xtask inrou-guest-qualification` and the full
SoraCloud readiness profile run this file. It starts the disposable four-validator network of
`taira_devnet.py`, so the signed deployment, artifact preseed, placement and routed health checks
are the ones an operator uses, and every guest is launched by an unmodified `iroha3d_taira`.

`taira_devnet.py up` proves the signed deployment, four distinct routed replicas and one graceful
validator restart. This file then examines the running workers from the host and from inside each
guest, kills one validator without warning, and proves that nothing is left after teardown. The
evidence file is written only after every step has passed.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import http.client
import json
import math
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from typing import Any, Callable, NoReturn, Sequence

if sys.version_info < (3, 11):
    sys.exit("Inrou guest qualification failed: it requires Python 3.11 or newer")

import taira_devnet as devnet  # noqa: E402


EVIDENCE_SCHEMA_VERSION = 1
GUEST_ASSETS_FILE = "guest-assets.json"
WORKER_PROCESSES = 4
WORKER_NAME = re.compile(r"worker-([0-3])-[0-9a-f]{64}")
FIREWALL_CHAIN = re.compile(r"\bIROHA_INROU_S[0-9]+_V[0-9]+\b")
# Host limits of one worker: the admitted guest resources plus the fixed cost of its VMM.
# `SORA_INROU_VMM_*_OVERHEAD_*_V1` and `inrou_cgroup.rs` own these numbers.
VMM_CPU_OVERHEAD_MILLIS = 250
VMM_MEMORY_OVERHEAD_BYTES = 256 * 1024 * 1024
WORKER_PIDS_MAX = 64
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

    def text(self, path: Path) -> str:
        """Read one small kernel text file."""

        try:
            return path.read_text(encoding="ascii")
        except (OSError, UnicodeDecodeError) as error:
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
                status = (entry / "status").read_text(encoding="ascii")
            except (FileNotFoundError, ProcessLookupError):
                continue
            except (OSError, UnicodeDecodeError) as error:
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


def require_io_limits(text: str) -> int:
    """Require the same bandwidth ceiling on every backing device and count the devices."""

    expected = {
        "rbps": str(WORKER_IO_BYTES_PER_SECOND),
        "wbps": str(WORKER_IO_BYTES_PER_SECOND),
        "riops": str(WORKER_IO_OPERATIONS_PER_SECOND),
        "wiops": str(WORKER_IO_OPERATIONS_PER_SECOND),
    }
    rows = text.splitlines()
    for row in rows:
        device, *limits = row.split()
        observed = dict(limit.partition("=")[::2] for limit in limits)
        require(observed, expected, f"worker io.max of device {device}")
    if not rows:
        fail("worker io.max limits no backing device")
    return len(rows)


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
    for name in ISOLATED_NAMESPACES:
        if host.namespace(guest, name) == host.namespace(supervisor, name):
            fail(f"slot {slot} shares the validator's {name} namespace")
    require_no_routes(host, guest)

    limits = {
        name: host.text(worker / name).strip() for name in resources.host_limits()
    }
    require(limits, resources.host_limits(), f"host limits of slot {slot}")
    return {
        "slot": slot,
        "worker": worker.name,
        "guest_pid": guest,
        "members": members,
        "limits": limits,
        "limited_devices": require_io_limits(host.text(worker / "io.max")),
    }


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


def worker_listener(target: Path, peer: int) -> tuple[str, int]:
    """Find the listener that one validator published for its only healthy replica."""

    config = target / f"peer{peer}.toml"
    state = Path(devnet.section_assignment(config, "soracloud_runtime", "state_dir"))
    if not state.is_absolute():
        state = target / state
    listeners = []
    for path in sorted(state.glob("services/*/*/hosted_http_runtime.json")):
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
    attestation: dict[str, Any], health: dict[str, Any], resources: Resources, port: int
) -> None:
    """Compare what the guest kernel applies with the admitted manifest."""

    expected = {
        "schema_version": 1,
        "replica_slot": health["replica_slot"],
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
    run: Callable[..., subprocess.CompletedProcess[Any]],
) -> list[dict[str, Any]]:
    """Examine all four workers from the host and from inside their guests."""

    stage = target / devnet.INROU_STAGE_DIRECTORY
    resources = Resources.from_stage(stage)
    port = guest_port(stage)

    def observe(peer: int) -> dict[str, Any]:
        worker = observe_worker(host, peer, processes[peer], resources)
        listener = worker_listener(target, peer)
        require_isolated_paths(run, worker["guest_pid"], http_address(roots[peer]), listener)
        health = guest_json(listener, "/health")
        attestation = guest_json(listener, "/attestation-v1")
        require_guest_attestation(attestation, health, resources, port)
        return {**worker, "peer": peer, "health": health, "attestation": attestation}

    observations = [observe(peer) for peer in range(devnet.PEER_COUNT)]
    replicas = sorted(row["health"]["replica_slot"] for row in observations)
    require(replicas, list(range(1, devnet.PEER_COUNT + 1)), "replica slots of the four hosts")
    return observations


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


def firewall_rules(run: Callable[..., subprocess.CompletedProcess[Any]]) -> list[str]:
    """List the filter rules that mention an Inrou chain."""

    listing = run(["iptables", "-w", "5", "-S"], timeout=30).stdout or ""
    return [line for line in listing.splitlines() if FIREWALL_CHAIN.search(line)]


def require_unused_host(
    host: Host, root: Path, run: Callable[..., subprocess.CompletedProcess[Any]]
) -> None:
    """Refuse to start beside anything that already hosts guests here."""

    try:
        require_vacant(host, run)
    except devnet.DevnetError as error:
        fail(
            f"{error}. Another validator may host guests here. If they belong to a network of "
            f"this tool, run: python3 scripts/taira_devnet.py --dir {root} down"
        )


def require_vacant(host: Host, run: Callable[..., subprocess.CompletedProcess[Any]]) -> None:
    """Require that no Inrou process, cgroup or filter rule exists on this host."""

    for slot in range(devnet.TAIRA_INROU_IDENTITY_SLOTS):
        require(host.slot_processes(slot), [], f"processes with the identity of slot {slot}")
        require(
            [worker.name for worker in host.slot_workers(slot)], [], f"worker cgroups of slot {slot}"
        )
    require(firewall_rules(run), [], "Inrou filter rules")


def write_evidence(path: Path, evidence: dict[str, Any]) -> None:
    """Publish the finished evidence once, readable only by its owner."""

    payload = json.dumps(evidence, ensure_ascii=True, indent=2, sort_keys=True) + "\n"
    descriptor, staged = tempfile.mkstemp(prefix=f".{path.name}.", dir=path.parent)
    try:
        with os.fdopen(descriptor, "w", encoding="ascii") as stream:
            stream.write(payload)
            stream.flush()
            os.fsync(stream.fileno())
        os.link(staged, path)
    except FileExistsError:
        fail(f"evidence appeared at {path} during the qualification")
    finally:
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
    require_unused_host(host, root, run)
    target = devnet.network_dir(root)
    up = devnet.parser().parse_args(
        [
            "--dir", str(root), "up",
            "--timeout-seconds", str(args.timeout_seconds),
            "--inrou-canary-dir", str(args.inrou_canary_dir or root),
            "--keep-failed-network",
        ]
    )
    up.target_dir = args.target_dir or root / "cargo-target"

    report: dict[str, Any] | None = None
    scratch: Path | None = None
    crashed: int | None = None
    processes: tuple[dict[str, object], ...] = ()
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
        before = observe_network(host, target, roots, processes, probe)

        # A different host than the graceful restart, so both paths leave their own evidence.
        victim = (restarted + 1) % devnet.PEER_COUNT
        print(f"Killing peer{victim} to test guest teardown and recovery...", flush=True)
        crashed = victim
        orphan_seconds = crash_validator(host, target, victim, processes)
        current = restart_crashed_validator(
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
        processes, crashed = current, None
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
        after = observe_network(host, target, roots, processes, probe)
        require_crash_recovery(before, after, victim)

        print("Stopping the network and checking what remains...", flush=True)
        stopping = time.monotonic()
        devnet.down(up, run=run)
        stop_seconds = time.monotonic() - stopping
        require_vacant(host, run)
    except BaseException:
        # `up` already stopped, reported and kept a network that it could not finish.
        if report is not None and target.exists():
            devnet.dump_logs(target)
            stopped = devnet.stop_network(
                root,
                run,
                tolerate_failure=True,
                expected_partial_peer_index=crashed,
                expected_partial_processes=processes or None,
            )
            print(
                f"{'Stopped' if stopped else 'Could not stop'} the failed network. "
                f"Its files are kept in {target}",
                file=sys.stderr,
            )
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
