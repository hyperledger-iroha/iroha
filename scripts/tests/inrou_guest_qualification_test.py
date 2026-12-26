"""Host-independent tests of the stock-daemon Inrou guest qualification."""

from __future__ import annotations

import http.server
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import threading
import types
from typing import Callable

import pytest


REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "scripts"))
try:
    import inrou_guest_qualification as module
finally:
    sys.path.remove(str(REPO_ROOT / "scripts"))

devnet = module.devnet
RESOURCES = module.Resources(
    cpu_millis=500,
    memory_bytes=512 * 1024 * 1024,
    ephemeral_storage_bytes=64 * 1024 * 1024,
    max_open_files_per_process=512,
    max_tasks=64,
)
SLOT = 2
IDENTITY = 70_002
SUPERVISOR = 900
WATCHDOG, BWRAP, REAPER, GUEST = 910, 911, 912, 913


class FakeKernel:
    """One host whose procfs and cgroupfs hold a correct live worker."""

    def __init__(self, root: Path) -> None:
        self.root = root
        self.host = module.Host(
            proc=root / "proc", workers=root / "iroha-inrou-v1", block_devices=root / "block"
        )
        self.host.proc.mkdir(parents=True)
        self.host.workers.mkdir()
        self.programs = {}
        for name in ("iroha3d_taira", "bwrap", "qemu"):
            self.programs[name] = root / name
            self.programs[name].write_bytes(name.encode())
        self.worker = self.host.workers / f"worker-{SLOT}-{'ab' * 32}"
        self.worker.mkdir()
        for name, value in RESOURCES.host_limits().items():
            (self.worker / name).write_text(f"{value}\n")
        self.io_max = "8:0 rbps=67108864 wbps=67108864 riops=1024 wiops=1024\n"
        (self.worker / "io.max").write_text(self.io_max)
        (self.worker / "pids.events").write_text("max 0\n")
        (self.worker / "cgroup.procs").write_text("910\n911\n912\n913\n")
        self.process(SUPERVISOR, 1, "iroha3d_taira", namespace="1", cgroup="/system.slice")
        self.process(WATCHDOG, SUPERVISOR, "iroha3d_taira", namespace="1")
        self.process(BWRAP, WATCHDOG, "bwrap", namespace="1")
        self.process(REAPER, BWRAP, "bwrap", namespace="2")
        self.process(GUEST, REAPER, "qemu", namespace="2", uid=IDENTITY)
        # The disk images are on a partition of 8:0, and the daemon limits that whole disk.
        disk = root / "devices" / "sda"
        (disk / "sda1").mkdir(parents=True)
        (disk / "dev").write_text("8:0\n")
        (disk / "sda1" / "dev").write_text("8:1\n")
        (disk / "sda1" / "partition").write_text("1\n")
        image = root / "rootfs.ext4"
        image.write_bytes(b"disk")
        device = image.stat().st_dev
        self.host.block_devices.mkdir()
        entry = self.host.block_devices / f"{os.major(device)}:{os.minor(device)}"
        entry.symlink_to(disk / "sda1")
        descriptors = self.host.proc / str(GUEST) / "fd"
        descriptors.mkdir()
        (descriptors / "0").symlink_to("/dev/null")
        (descriptors / "9").symlink_to(image)
        (descriptors / "10").symlink_to(root / "closed")
        (self.host.proc / str(GUEST) / "maps").write_text(
            "7f0000000000-7f0000001000 rw-s 00000000 00:01 7 /dev/zero (deleted)\n"
            "ffffffffff600000-ffffffffff601000 --xp 00000000 00:00 0 [vsyscall]\n"
        )
        network = self.host.proc / str(GUEST) / "net"
        network.mkdir()
        (network / "dev").write_text("Inter-| Receive\n face |bytes\n    lo: 0 0\n")
        (network / "route").write_text("Iface Destination Gateway\n")
        (network / "ipv6_route").write_text("0 80 0 0 lo\n")
        program = self.programs["iroha3d_taira"].stat()
        self.daemon = {
            "pid": SUPERVISOR,
            "executable_device": program.st_dev,
            "executable_inode": program.st_ino,
        }

    def process(
        self, pid: int, parent: int, program: str, *, namespace: str, uid: int = 0, cgroup: str = ""
    ) -> None:
        directory = self.host.proc / str(pid)
        (directory / "ns").mkdir(parents=True)
        for name in module.ISOLATED_NAMESPACES:
            (directory / "ns" / name).symlink_to(f"{name}:[{namespace}]")
        (directory / "exe").symlink_to(self.programs[program])
        path = cgroup or f"/iroha-inrou-v1/{self.worker.name}"
        (directory / "cgroup").write_text(f"0::{path}\n")
        ids = "\t".join([str(uid)] * 4)
        capabilities = "".join(
            f"{name}:\t{'0' * 16}\n" for name in ("CapInh", "CapPrm", "CapEff", "CapBnd", "CapAmb")
        )
        (directory / "status").write_text(
            f"Name:\tx\nPPid:\t{parent}\nUid:\t{ids}\nGid:\t{ids}\n{capabilities}"
            "NoNewPrivs:\t1\nSeccomp:\t2\n"
        )

    def edit(self, path: str, old: str, new: str) -> None:
        file = self.root / path
        text = file.read_text()
        assert old in text
        file.write_text(text.replace(old, new))

    def observe(self) -> dict:
        return module.observe_worker(self.host, SLOT, self.daemon, RESOURCES)


@pytest.fixture
def kernel(tmp_path: Path) -> FakeKernel:
    return FakeKernel(tmp_path)


def test_a_correct_worker_is_described(kernel: FakeKernel) -> None:
    observed = kernel.observe()
    assert observed["guest_pid"] == GUEST
    assert observed["members"] == [WATCHDOG, BWRAP, REAPER, GUEST]
    assert observed["limited_devices"] == observed["used_devices"] == ["8:0"]
    assert observed["namespaces"] == {name: f"{name}:[2]" for name in module.ISOLATED_NAMESPACES}
    assert observed["limits"]["memory.max"] == str(768 * 1024 * 1024)
    assert observed["limits"]["cpu.max"] == "75000 100000"


WORKER = f"iroha-inrou-v1/worker-{SLOT}-{'ab' * 32}"


@pytest.mark.parametrize(
    ("path", "old", "new", "reason"),
    [
        (f"{WORKER}/memory.max", "805306368", "max", "host limits"),
        (f"{WORKER}/memory.swap.max", "0", "max", "host limits"),
        (f"{WORKER}/cpu.max", "75000", "max", "host limits"),
        (f"{WORKER}/pids.max", "96", "max", "host limits"),
        (f"{WORKER}/pids.events", "max 0", "max 3", "threads that the kernel refused"),
        (f"{WORKER}/io.max", "wbps=67108864", "wbps=max", "io.max"),
        (f"{WORKER}/io.max", "8:0 rbps=67108864 wbps=67108864 riops=1024 wiops=1024\n", "",
         "no backing device"),
        (f"{WORKER}/cgroup.procs", "912\n", "", "expected exactly 4"),
        ("proc/910/status", "PPid:\t900", "PPid:\t1", "watchdog parent"),
        ("proc/913/status", f"Uid:\t{IDENTITY}\t{IDENTITY}", f"Uid:\t{IDENTITY}\t0", "expected its VMM"),
        ("proc/913/status", "CapEff:\t0", "CapEff:\t1", "CapEff"),
        ("proc/913/status", "CapBnd:\t0000000000000000\n", "", "CapBnd"),
        ("proc/913/status", "NoNewPrivs:\t1", "NoNewPrivs:\t0", "NoNewPrivs"),
        ("proc/913/status", "Seccomp:\t2", "Seccomp:\t0", "seccomp"),
        ("proc/912/status", "Gid:\t0", f"Gid:\t{IDENTITY}", "identity of slot"),
        ("proc/912/cgroup", "/iroha-inrou-v1/", "/system.slice/", "cgroup of process"),
        ("proc/913/net/dev", "    lo: 0 0\n", "    lo: 0 0\n  eth0: 0 0\n", "interfaces"),
        ("proc/913/net/route", "Gateway\n", "Gateway\neth0 0 0\n", "IPv4 routes"),
        ("proc/913/net/ipv6_route", "0 80 0 0 lo\n", "0 80 0 0 eth0\n", "IPv6 routes"),
        # The disk images are on 8:0, but only another disk has a limit.
        (f"{WORKER}/io.max", "8:0", "8:16", r"no I/O limit on \['8:0'\]"),
    ],
)
def test_each_weakened_isolation_property_is_refused(
    kernel: FakeKernel, path: str, old: str, new: str, reason: str
) -> None:
    kernel.edit(path, old, new)
    with pytest.raises(devnet.DevnetError, match=reason):
        kernel.observe()


@pytest.mark.parametrize("name", module.ISOLATED_NAMESPACES)
def test_a_namespace_shared_with_the_validator_is_refused(kernel: FakeKernel, name: str) -> None:
    link = kernel.host.proc / str(GUEST) / "ns" / name
    link.unlink()
    link.symlink_to(f"{name}:[1]")
    with pytest.raises(devnet.DevnetError, match=f"{name} namespace"):
        kernel.observe()


def test_every_disk_with_a_file_of_the_guest_needs_its_own_limit(kernel: FakeKernel) -> None:
    second = kernel.host.block_devices / "259:0"
    second.mkdir()
    (second / "dev").write_text("259:0\n")
    maps = kernel.host.proc / str(GUEST) / "maps"
    mapped = "7f0000002000-7f0000003000 r-xp 00000000 103:00 12 /usr/bin/qemu-system-x86_64\n"
    maps.write_text(maps.read_text() + mapped)
    with pytest.raises(devnet.DevnetError, match=r"no I/O limit on \['259:0'\]"):
        kernel.observe()
    (kernel.worker / "io.max").write_text(kernel.io_max + kernel.io_max.replace("8:0", "259:0"))
    assert kernel.observe()["used_devices"] == ["259:0", "8:0"]
    # Without one observed file the limited devices would prove nothing.
    maps.write_text("")
    (kernel.host.proc / str(GUEST) / "fd" / "9").unlink()
    with pytest.raises(devnet.DevnetError, match="no file on a block device"):
        kernel.observe()


@pytest.mark.parametrize("name", module.ISOLATED_NAMESPACES)
def test_two_guests_that_share_a_namespace_are_refused(name: str) -> None:
    guests = [
        {"namespaces": {kind: f"{kind}:[{peer}]" for kind in module.ISOLATED_NAMESPACES}}
        for peer in range(4)
    ]
    module.require_separate_workers(guests)
    guests[3]["namespaces"][name] = guests[1]["namespaces"][name]
    with pytest.raises(devnet.DevnetError, match=f"two guests share one {name} namespace"):
        module.require_separate_workers(guests)


def test_a_launcher_other_than_the_stock_daemon_is_refused(kernel: FakeKernel) -> None:
    link = kernel.host.proc / str(WATCHDOG) / "exe"
    link.unlink()
    link.symlink_to(kernel.programs["bwrap"])
    with pytest.raises(devnet.DevnetError, match="stock daemon watchdogs"):
        kernel.observe()


def test_two_workers_or_a_foreign_cgroup_are_refused(kernel: FakeKernel) -> None:
    second = kernel.host.workers / f"worker-{SLOT}-{'cd' * 32}"
    second.mkdir()
    with pytest.raises(devnet.DevnetError, match="2 worker cgroups"):
        kernel.observe()
    second.rename(kernel.host.workers / "worker-2-short")
    with pytest.raises(devnet.DevnetError, match="not an Inrou worker"):
        kernel.observe()


def listing(*lines: str):
    def run(command, **_options):
        assert command == ["iptables", "-w", "5", "-S"]
        return types.SimpleNamespace(stdout="\n".join(("-P OUTPUT ACCEPT", *lines)) + "\n")

    return run


def installed_rules(slot: int, port: int) -> list[str]:
    """The listing of one installed chain, built from the words in the daemon's own source."""
    source = (REPO_ROOT / "crates/iroha_inrou_owner/src/firewall.rs").read_text()
    [form] = re.findall(r'format!\("(IROHA_INROU_S[^"]*)", slot\.index\(\)\)', source)
    chain = form.replace("{}", str(slot))
    listener = source.split("fn listener_rule(")[1].split("fn ")[0]
    listener = listener.replace("&chain(slot)", f'"{chain}"').replace("&port.to_string()", f'"{port}"')
    rules = [
        f"-N {chain}",
        f"-A OUTPUT -j {chain}",
        " ".join(re.findall(r'"([^"]*)"', listener)),
        f"-A {chain} -m comment --comment iroha-inrou-owned-v1-slot-{slot} -j RETURN",
    ]
    assert rules[2].startswith(f"-A {chain} -d 127.0.0.1/32 ") and f"--dport {port} " in rules[2]
    # The harness and the daemon ask `iptables` the same question.
    assert 'words(&["-w", "5"])' in source and 'words(&["-S"])' in source
    return rules


def test_a_running_guest_needs_its_installed_filter_chain() -> None:
    rules = installed_rules(SLOT, 41_000)
    assert module.firewall_rules(listing(*rules, "-N DOCKER")) == rules
    module.require_firewall(rules, SLOT, 41_000)
    for missing in rules[:3]:
        with pytest.raises(devnet.DevnetError, match="slot 2 has no filter rule"):
            module.require_firewall([rule for rule in rules if rule != missing], SLOT, 41_000)
    for slot, port in ((1, 41_000), (SLOT, 41_001)):
        with pytest.raises(devnet.DevnetError, match="has no filter rule"):
            module.require_firewall(rules, slot, port)


def test_every_worker_is_examined_with_its_own_chain_and_listener(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    rules = [rule for slot in range(4) for rule in installed_rules(slot, 41_000 + slot)]

    shared: dict[int, int] = {}

    def observe(_host, slot, _daemon, _resources) -> dict:
        names = {kind: f"{kind}:[{shared.get(slot, slot)}]" for kind in module.ISOLATED_NAMESPACES}
        return {"slot": slot, "guest_pid": slot, "namespaces": names}

    monkeypatch.setattr(module.Resources, "from_stage", lambda _stage: RESOURCES)
    monkeypatch.setattr(module, "guest_port", lambda _stage: 8787)
    monkeypatch.setattr(module, "observe_worker", observe)
    monkeypatch.setattr(module, "worker_listener", lambda _target, peer: ("127.0.0.1", 41_000 + peer))
    monkeypatch.setattr(module, "launch_id", lambda _target, _peer: LAUNCH)
    monkeypatch.setattr(module, "require_isolated_paths", lambda *_arguments: None)
    monkeypatch.setattr(module, "guest_json", lambda address, _route: health(address[1] - 40_999))
    monkeypatch.setattr(module, "require_guest_attestation", lambda *_arguments: None)
    roots = [f"http://127.0.0.1:{29_080 + peer}" for peer in range(4)]

    def examine(lines: list[str]) -> list[dict]:
        return module.observe_network(
            module.Host(), tmp_path, roots, [{}] * 4, subprocess.run, listing(*lines)
        )

    assert [row["slot"] for row in examine(rules)] == [0, 1, 2, 3]
    with pytest.raises(devnet.DevnetError, match="guest of slot 3 has no filter rule"):
        examine([rule for rule in rules if "S3" not in rule])
    # Each guest alone is isolated from its validator, but two of them share their namespaces.
    shared[3] = 1
    with pytest.raises(devnet.DevnetError, match="two guests share one"):
        examine(rules)


def test_teardown_requires_processes_cgroups_and_rules_to_be_gone(kernel: FakeKernel) -> None:
    with pytest.raises(devnet.DevnetError, match="processes with the identity of slot 2"):
        module.require_vacant(kernel.host, listing())
    shutil.rmtree(kernel.host.proc / str(GUEST))
    with pytest.raises(devnet.DevnetError, match="worker cgroups of slot 2"):
        module.require_vacant(kernel.host, listing())
    shutil.rmtree(kernel.worker)
    for slot in (2, 9):
        with pytest.raises(devnet.DevnetError, match=f"filter rules of slot {slot}"):
            module.require_vacant(kernel.host, listing(f"-N IROHA_INROU_S{slot}_V1"))
    module.require_vacant(kernel.host, listing("-N DOCKER"))


def test_a_process_name_with_other_bytes_does_not_stop_the_census(kernel: FakeKernel) -> None:
    kernel.process(77, 1, "bwrap", namespace="1", cgroup="/user.slice")
    status = kernel.host.proc / "77" / "status"
    status.write_bytes(status.read_bytes().replace(b"Name:\tx", b"Name:\tcaf\xc3\xa9 \xff"))
    assert kernel.host.slot_processes(SLOT) == [GUEST]
    status.write_bytes(status.read_bytes().replace(b"Uid:\t0", f"Uid:\t{IDENTITY}".encode()))
    assert kernel.host.slot_processes(SLOT) == [77, GUEST]
    assert kernel.host.status(77)["PPid"] == "1"


def test_a_guest_that_outlives_its_validator_fails(
    kernel: FakeKernel, monkeypatch: pytest.MonkeyPatch
) -> None:
    signals = []
    ops = types.SimpleNamespace(
        send_signal=lambda descriptor, number: signals.append((descriptor, number)) or True,
        wait_readable=lambda *_arguments: True,
        close_pidfd=lambda _descriptor: None,
    )
    monkeypatch.setattr(devnet, "_PROCESS_OPS", ops)
    monkeypatch.setattr(devnet, "_bind_taira_process_identity", lambda _identity: 77)
    monkeypatch.setattr(module, "ORPHAN_KILL_SECONDS", 0.0)
    processes = [{}, {}, kernel.daemon, {}]
    with pytest.raises(devnet.DevnetError, match="survived its supervisor"):
        module.crash_validator(kernel.host, kernel.root, SLOT, processes)
    shutil.rmtree(kernel.host.proc / str(GUEST))
    (kernel.worker / "cgroup.procs").write_text("")
    assert module.crash_validator(kernel.host, kernel.root, SLOT, processes) >= 0
    assert signals == [(77, module.signal.SIGKILL)] * 2


LAUNCH = "0a" * 16
NEXT_LAUNCH = "0b" * 16


def health(slot: int, boot: int = 2, guest: str = "a") -> dict:
    return {
        "replica_slot": slot,
        "app_data_marker_sha256": f"{slot}" * 64,
        "boot_sequence": boot,
        "guest_boot_id_sha256": guest * 64,
    }


def rows(crashed: dict | None = None) -> list[dict]:
    """Four running guests after the graceful restart of peer1."""

    result = [
        {
            "peer": peer,
            "members": [peer],
            "health": health(peer + 1, 2 if peer == 1 else 1),
            "attestation": {"launch_id": LAUNCH},
        }
        for peer in range(4)
    ]
    if crashed is not None:
        result[1] = {
            "peer": 1,
            "members": [99],
            "health": crashed,
            "attestation": {"launch_id": NEXT_LAUNCH},
        }
    return result


def test_a_guest_that_booted_more_often_than_planned_fails_the_run() -> None:
    module.require_planned_boots(rows(), 1)
    for peer, boot in ((0, 2), (1, 1), (1, 3), (3, 2)):
        replaced = rows()
        replaced[peer]["health"] = health(peer + 1, boot)
        with pytest.raises(devnet.DevnetError, match=f"guest boots on peer{peer}"):
            module.require_planned_boots(replaced, 1)


def test_crash_recovery_requires_one_durable_reboot_and_no_other_change() -> None:
    module.require_crash_recovery(rows(), rows(health(2, 3, "b")), 1)
    for recovered in (health(2, 2, "b"), health(2, 4, "b"), health(2, 3, "a"), health(3, 3, "b")):
        with pytest.raises(devnet.DevnetError):
            module.require_crash_recovery(rows(), rows(recovered), 1)
    lost = health(2, 3, "b") | {"app_data_marker_sha256": "f" * 64}
    with pytest.raises(devnet.DevnetError, match="app_data_marker"):
        module.require_crash_recovery(rows(), rows(lost), 1)
    repeated = rows(health(2, 3, "b"))
    repeated[1]["attestation"] = {"launch_id": LAUNCH}
    with pytest.raises(devnet.DevnetError, match="identity of an earlier launch"):
        module.require_crash_recovery(rows(), repeated, 1)
    changed = rows(health(2, 3, "b"))
    changed[3]["members"] = [1234]
    with pytest.raises(devnet.DevnetError, match="surviving peer3"):
        module.require_crash_recovery(rows(), changed, 1)


def attestation() -> dict:
    return {
        "schema_version": 1,
        "replica_slot": 3,
        "launch_id": LAUNCH,
        "process": {
            "uid": 1000,
            "gid": 1000,
            "supplementary_gids": [],
            "effective_capabilities": "0" * 16,
            "bounding_capabilities": "0" * 16,
            "no_new_privileges": True,
            "open_files_soft": 512,
            "open_files_hard": 512,
        },
        "cgroup": {
            "cpu_max": "50000 100000",
            "memory_max": str(512 * 1024 * 1024),
            "memory_swap_max": "0",
            "pids_max": "64",
        },
        "service_mount": {
            "filesystem": "tmpfs",
            "total_bytes": 64 * 1024 * 1024,
            "uid": 1000,
            "gid": 1000,
            "mode": "0700",
            "options": ["nodev", "noexec", "nosuid", "rw"],
        },
        "hardening": {
            "marker": module.GUEST_HARDENING_MARKER,
            "marker_uid": 0,
            "marker_gid": 0,
            "marker_mode": "0444",
            "root_shell": "/usr/sbin/nologin",
            "service_shell": "/usr/sbin/nologin",
            "masked_units": list(module.GUEST_SSH_UNITS),
        },
        "listening_tcp_ports": [8787],
    }


def test_the_guest_attestation_must_match_the_admitted_manifest() -> None:
    module.require_guest_attestation(attestation(), health(3), RESOURCES, 8787, LAUNCH)
    changes = (
        ("process", "uid", 0),
        ("process", "no_new_privileges", False),
        ("process", "bounding_capabilities", "0" * 15 + "1"),
        ("cgroup", "memory_max", "max"),
        ("cgroup", "pids_max", "max"),
        ("service_mount", "options", ["nodev", "nosuid", "rw"]),
        ("hardening", "masked_units", ["ssh.service"]),
    )
    for group, name, value in changes:
        changed = attestation()
        changed[group][name] = value
        with pytest.raises(devnet.DevnetError, match=f"guest {group}"):
            module.require_guest_attestation(changed, health(3), RESOURCES, 8787, LAUNCH)
    for ports in ([22, 8787], [], None):
        with pytest.raises(devnet.DevnetError, match="listens on"):
            module.require_guest_attestation(
                attestation() | {"listening_tcp_ports": ports}, health(3), RESOURCES, 8787, LAUNCH
            )
    with pytest.raises(devnet.DevnetError, match="replica_slot"):
        module.require_guest_attestation(attestation(), health(1), RESOURCES, 8787, LAUNCH)
    # The guest still runs with the files of an earlier launch.
    with pytest.raises(devnet.DevnetError, match="launch_id"):
        module.require_guest_attestation(attestation(), health(3), RESOURCES, 8787, NEXT_LAUNCH)


def test_the_launch_identity_comes_from_the_validators_only_launch_record(tmp_path: Path) -> None:
    (tmp_path / "peer2.toml").write_text('[soracloud_runtime]\nstate_dir = "./runtime/peer2"\n')
    root = tmp_path / "runtime/peer2/services/canary/v1/replica-3"
    record = root / module.LAUNCH_METADATA
    with pytest.raises(devnet.DevnetError, match="0 guest launch records"):
        module.launch_id(tmp_path, 2)
    record.parent.mkdir(parents=True)
    record.write_text(f"instance-id: inrou-{LAUNCH}\nlocal-hostname: inrou-canary-3\n")
    assert module.launch_id(tmp_path, 2) == LAUNCH
    record.write_text(f"instance-id: {LAUNCH}\nlocal-hostname: inrou-canary-3\n")
    with pytest.raises(devnet.DevnetError, match="names no launch identity"):
        module.launch_id(tmp_path, 2)
    second = root.with_name("replica-4") / module.LAUNCH_METADATA
    second.parent.mkdir(parents=True)
    second.write_text(f"instance-id: inrou-{LAUNCH}\n")
    with pytest.raises(devnet.DevnetError, match="2 guest launch records"):
        module.launch_id(tmp_path, 2)


def test_isolation_probes_need_a_working_control_connection() -> None:
    torii, listener = ("127.0.0.1", 1), ("127.0.0.1", 2)

    def probe(refused: set[str]):
        def run(command, **options):
            kind = "guest" if command[0] == "/usr/bin/nsenter" else (
                "user" if options.get("user") == 65_534 else "root"
            )
            return types.SimpleNamespace(returncode=7 if f"{kind}:{command[-1]}" in refused else 0)

        return run

    module.require_isolated_paths(probe({"guest:1", "user:2"}), GUEST, torii, listener)
    for refused, reason in (
        ({"user:2"}, "reaches a validator port"),
        ({"guest:1"}, "other than its root supervisor"),
        ({"root:1", "guest:1", "user:2"}, "does not listen"),
        ({"root:2", "guest:1", "user:2"}, "does not accept its supervisor"),
    ):
        with pytest.raises(devnet.DevnetError, match=reason):
            module.require_isolated_paths(probe(refused), GUEST, torii, listener)
    broken = lambda *_arguments, **_options: types.SimpleNamespace(returncode=1)
    with pytest.raises(devnet.DevnetError, match="failed with status 1"):
        module.connects(broken, torii)


def test_the_connection_probe_reports_real_sockets() -> None:
    with http.server.HTTPServer(("127.0.0.1", 0), http.server.BaseHTTPRequestHandler) as server:
        address = ("127.0.0.1", server.server_port)
        assert module.connects(subprocess.run, address)
    assert not module.connects(subprocess.run, address)


def test_guest_responses_are_bounded_json_objects() -> None:
    bodies = {"/good": b'{"a":1}', "/list": b"[]", "/large": b"1" * (module.RESPONSE_MAX_BYTES + 1)}

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self) -> None:
            body = bodies.get(self.path, b"{}")
            self.send_response(200 if self.path in bodies else 500)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_arguments: object) -> None:
            pass

    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        address = ("127.0.0.1", server.server_port)
        assert module.guest_json(address, "/good") == {"a": 1}
        for route in ("/list", "/large", "/error"):
            with pytest.raises(devnet.DevnetError):
                module.guest_json(address, route)
        server.shutdown()


def test_the_worker_listener_comes_from_the_validators_runtime_state(tmp_path: Path) -> None:
    state = tmp_path / "runtime"
    (tmp_path / "peer1.toml").write_text(f'[soracloud_runtime]\nstate_dir = "{state}"\n')
    old = state / "services" / "sc-a" / "sc-1" / "hosted_http_runtime.json"
    new = state / "services" / "sc-a" / "sc-2" / "hosted_http_runtime.json"
    for path, url in ((old, None), (new, "http://127.0.0.1:41000/")):
        path.parent.mkdir(parents=True)
        path.write_text(json.dumps({"replicas": [{"listen_base_url": url}]}))
    assert module.worker_listener(tmp_path, 1) == ("127.0.0.1", 41_000)
    new.write_text(json.dumps({"replicas": [{"listen_base_url": "http://10.0.0.1:41000/"}]}))
    with pytest.raises(devnet.DevnetError, match="loopback"):
        module.worker_listener(tmp_path, 1)
    new.unlink()
    with pytest.raises(devnet.DevnetError, match="0 worker listeners"):
        module.worker_listener(tmp_path, 1)


def test_resources_and_port_come_from_the_signed_stage(tmp_path: Path) -> None:
    container = tmp_path / devnet.INROU_STAGE_CONTAINER_FILE
    fields = {name: getattr(RESOURCES, name) for name in RESOURCES.__dataclass_fields__}
    container.write_text(json.dumps({"resources": fields}))
    assert module.Resources.from_stage(tmp_path) == RESOURCES
    container.write_text(json.dumps({"resources": fields | {"max_tasks": 0}}))
    with pytest.raises(devnet.DevnetError, match="non-positive"):
        module.Resources.from_stage(tmp_path)
    service = tmp_path / devnet.INROU_STAGE_SERVICE_FILE
    service.write_text(json.dumps({"route": {"service_port": 8787}}))
    assert module.guest_port(tmp_path) == 8787
    service.write_text(json.dumps({"route": None}))
    with pytest.raises(devnet.DevnetError, match="service port"):
        module.guest_port(tmp_path)


def test_host_limits_match_the_daemons_constants() -> None:
    schema = (REPO_ROOT / "crates/iroha_data_model/src/soracloud/schema.rs").read_text()
    assert f"SORA_INROU_VMM_CPU_OVERHEAD_MILLIS_V1: u64 = {module.VMM_CPU_OVERHEAD_MILLIS};" in schema
    assert "SORA_INROU_VMM_MEMORY_OVERHEAD_BYTES_V1: u64 = 256 * 1024 * 1024;" in schema
    runtime = REPO_ROOT / "crates/irohad/src"
    cgroup = (runtime / "soracloud_runtime/inrou_cgroup.rs").read_text()
    for line in (
        "INROU_CGROUP_CPU_PERIOD_MICROS: u64 = 100_000;",
        f"INROU_CGROUP_QEMU_PIDS_MAX: u64 = {module.WORKER_PIDS_MAX};",
        "INROU_CGROUP_QEMU_IO_BYTES_PER_SEC_MAX: u64 = 64 * 1024 * 1024;",
        "INROU_CGROUP_QEMU_IOPS_MAX: u64 = 1_024;",
        'INROU_CGROUP_SUBTREE_NAME: &str = "iroha-inrou-v1";',
    ):
        assert line in cgroup
    daemon = (runtime / "soracloud_runtime.rs").read_text()
    marker = module.GUEST_HARDENING_MARKER.replace("\n", "\\n\\\n")
    assert marker.removesuffix("\\\n") in daemon


def test_evidence_that_cannot_be_published_is_not_lost(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def refuse(*_arguments: object) -> None:
        raise PermissionError(1, "Operation not permitted")

    path = tmp_path / "evidence.json"
    with monkeypatch.context() as patch:
        patch.setattr(os, "link", refuse)
        with pytest.raises(devnet.DevnetError, match="Operation not permitted.*kept in (.*)") as error:
            module.write_evidence(path, {"result": "passed"})
    [kept] = tmp_path.iterdir()
    assert str(kept) in str(error.value)
    assert json.loads(kept.read_text()) == {"result": "passed"}
    kept.unlink()
    monkeypatch.setattr(os, "fsync", refuse)
    with pytest.raises(devnet.DevnetError, match="printed above"):
        module.write_evidence(path, {"result": "passed"})
    assert json.loads(capsys.readouterr().out) == {"result": "passed"}
    assert not list(tmp_path.iterdir())


def test_evidence_is_published_once_and_only_by_its_owner(tmp_path: Path) -> None:
    path = tmp_path / "evidence.json"
    module.write_evidence(path, {"result": "passed"})
    assert json.loads(path.read_text()) == {"result": "passed"}
    assert path.stat().st_mode & 0o777 == 0o600
    with pytest.raises(devnet.DevnetError, match="appeared"):
        module.write_evidence(path, {"result": "other"})
    assert json.loads(path.read_text()) == {"result": "passed"}
    assert [entry.name for entry in tmp_path.iterdir()] == ["evidence.json"]


def test_guest_images_need_the_preparers_completion_record(tmp_path: Path) -> None:
    record = tmp_path / module.GUEST_ASSETS_FILE
    assets = {
        "schema_version": 1,
        "guest_isa": "x86_64",
        "kernel": "vmlinux",
        "rootfs": "root.ext4",
        "initrd": "initrd.img",
    }
    record.write_text(json.dumps(assets))
    assert module.guest_images(tmp_path)[1] == tmp_path / "root.ext4"
    for change in ({"kernel": "../vmlinux"}, {"guest_isa": "aarch64"}, {"schema_version": 2}):
        record.write_text(json.dumps(assets | change))
        with pytest.raises(devnet.DevnetError):
            module.guest_images(tmp_path)
    record.unlink()
    with pytest.raises(devnet.DevnetError):
        module.guest_images(tmp_path)


def test_an_altered_guest_image_must_be_replaced_by_the_signed_one(tmp_path: Path) -> None:
    signed = tmp_path / devnet.INROU_STAGE_DIRECTORY / devnet.INROU_STAGE_GUEST_PAYLOAD
    signed = signed / "x86_64" / "vmlinux"
    replica = tmp_path / "state" / "peer2" / "services" / "web" / "v1" / "replicas" / "slot-3"
    kernel = replica / "inrou_bundle" / "inrou" / "x86_64" / "vmlinux"
    (tmp_path / "peer2.toml").write_text(
        f'[soracloud_runtime]\nstate_dir = "{tmp_path / "state" / "peer2"}"\n'
    )
    for path in (signed, kernel):
        path.parent.mkdir(parents=True)
        path.write_bytes(b"signed kernel")
    change = module.alter_unpacked_kernel(tmp_path, 2)
    assert change["offset"] == 6 and len(kernel.read_bytes()) == len(b"signed kernel")
    assert change["altered_sha256"] == module.sha256_file(kernel) != change["signed_sha256"]
    # A daemon that boots from what it finds leaves the changed byte there.
    with pytest.raises(devnet.DevnetError, match="guest kernel after the restart"):
        module.require_signed_kernel(tmp_path, 2, change)
    with pytest.raises(devnet.DevnetError, match="the killed validator had booted"):
        module.alter_unpacked_kernel(tmp_path, 2)
    kernel.write_bytes(b"signed kernel")
    module.require_signed_kernel(tmp_path, 2, change)
    kernel.unlink()
    with pytest.raises(devnet.DevnetError, match="0 unpacked guest kernels"):
        module.require_signed_kernel(tmp_path, 2, change)
    daemon = (REPO_ROOT / "crates/irohad/src/soracloud_runtime.rs").read_text()
    assert 'OsStr::new("inrou_bundle")' in daemon
    assert 'reset_inrou_child_directory(bundle_root, OsStr::new("inrou"), 0o700)' in daemon


def test_only_the_dead_owner_command_releases_a_slot(tmp_path: Path) -> None:
    assert module.reclaim_command("/b/iroha", 2) == [
        "/b/iroha", "taira", "stopped-owner-maintenance", "--dead-owner-slot", "2",
    ]
    source = (REPO_ROOT / "crates/iroha_cli/src/taira_stopped_owner_maintenance.rs").read_text()
    assert "    dead_owner_slot: Option<usize>," in source
    assert module.compiled_cli(tmp_path) is None
    built = tmp_path / "x86_64-unknown-linux-gnu" / devnet.TAIRA_BUILD_PROFILE / "iroha"
    built.parent.mkdir(parents=True)
    built.touch()
    assert module.compiled_cli(tmp_path) == built


class FakeNetwork:
    """Replaces only the devnet operations; the qualification order stays real."""

    def __init__(self, root: Path, monkeypatch: pytest.MonkeyPatch) -> None:
        self.calls: list[str] = []
        self.root = root
        self.target = devnet.network_dir(root)
        self.recovered = health(3, 2, "b")
        self.remains: dict[int, str] = {}
        self.alive: set[int] = set()
        self.commands: list[list[str]] = []
        self.killed = False
        self.while_stopping: Callable[[], None] = lambda: None
        cli = root / "cargo-target" / "x86_64-unknown-linux-gnu" / devnet.TAIRA_BUILD_PROFILE
        cli.mkdir(parents=True)
        self.cli = cli / "iroha"
        self.cli.touch()
        program = {"path": "/bin/true"}
        self.report = {
            "torii_roots": [f"http://127.0.0.1:{29_080 + peer}/" for peer in range(4)],
            "inrou_restart": {"peer_index": 1, "height_after": 9, "inrou_check": {}},
            "inrou_canary": {},
            "inrou_operator_preseed": {},
            "source_observation": {},
            "toolchain": {"iroha3d_taira": program, "iroha": program},
        }
        self.observed = 0
        for name in (
            "require_inrou_qualification_host",
            "require_inrou_live_continuity",
            "wait_for_cluster",
            "dump_logs",
        ):
            monkeypatch.setattr(devnet, name, self.step(name))
        monkeypatch.setattr(devnet, "up", self.step("up", self.start))
        monkeypatch.setattr(devnet, "down", self.step("down", lambda: self.while_stopping()))
        monkeypatch.setattr(devnet, "stop_network", self.stop)
        monkeypatch.setattr(devnet, "_matching_taira_processes", lambda _target: {0: [], 1: []})
        monkeypatch.setattr(devnet, "require_running_cohort", lambda *_a: ({}, {}, {}, {}))
        monkeypatch.setattr(
            devnet, "start_peer_after_restart", self.step("start_peer", lambda: ({}, {}, {}, {}))
        )
        monkeypatch.setattr(devnet, "run_inrou_check", self.step("check", lambda: ({}, 1, 2)))
        monkeypatch.setattr(module, "slot_remains", self.step("remains", lambda: dict(self.remains)))
        monkeypatch.setattr(module, "observe_network", self.step("observe", self.observe))
        monkeypatch.setattr(module, "crash_validator", self.step("crash", lambda: 0.25))
        monkeypatch.setattr(module, "alter_unpacked_kernel", self.step("alter", lambda: {"offset": 1}))
        monkeypatch.setattr(module, "require_signed_kernel", self.step("signed"))

    def step(self, name: str, result=lambda: None):
        def call(*_arguments, **_options):
            self.calls.append(name)
            return result()

        return call

    def stop(self, *_arguments: object, require_graceful: bool = False, **_options: object) -> bool:
        self.calls.append("graceful stop" if require_graceful else "stop_network")
        self.while_stopping()
        if require_graceful and self.killed:
            devnet.fail("peer2: bash failed: peer2 did not stop within 90 s after SIGTERM and was killed")
        return True

    def start(self) -> dict:
        self.target.mkdir()
        return self.report

    def observe(self) -> list[dict]:
        self.observed += 1
        result = rows()
        if self.observed == 2:
            result[2] = result[2] | {
                "members": [99],
                "health": self.recovered,
                "attestation": {"launch_id": NEXT_LAUNCH},
            }
        return result

    def run(self, command: list[str], **_options: object) -> None:
        self.calls.append("run")
        self.commands.append(command)
        if command[2:4] == ["stopped-owner-maintenance", "--dead-owner-slot"]:
            slot = int(command[4])
            if slot in self.alive:
                devnet.fail("another supervisor for that canonical identity is still running")
            del self.remains[slot]

    def qualify(self) -> dict:
        args = module.parser().parse_args(
            ["--inrou-canary-dir", "/canary", "--evidence", "/e", "--dir", str(self.root)]
        )
        return module.qualify(args, run=self.run)


def test_a_complete_pass_runs_every_step_in_order(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    network = FakeNetwork(tmp_path, monkeypatch)
    evidence = network.qualify()
    assert network.calls == [
        "require_inrou_qualification_host",
        "remains",
        "up",
        "observe",
        "crash",
        "alter",
        "run",
        "start_peer",
        "wait_for_cluster",
        "check",
        "require_inrou_live_continuity",
        "observe",
        "signed",
        "graceful stop",
        "down",
        "remains",
    ]
    assert evidence["result"] == "passed"
    assert evidence["crashed_peer"] == 2
    assert evidence["guest_kernel_altered_after_crash"] == {"offset": 1}


@pytest.mark.parametrize("failure", ["replacement", "recovery", "image", "vacancy"])
def test_a_failed_step_stops_the_network_and_yields_no_evidence(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, failure: str
) -> None:
    network = FakeNetwork(tmp_path, monkeypatch)
    if failure == "replacement":
        replaced = rows()
        replaced[3]["health"] = health(4, 2)
        monkeypatch.setattr(module, "observe_network", network.step("observe", lambda: replaced))
    elif failure == "recovery":
        network.recovered = health(3, 1, "a")
    elif failure == "image":
        refuse = lambda: devnet.fail("guest kernel after the restart")
        monkeypatch.setattr(module, "require_signed_kernel", network.step("signed", refuse))
    else:
        leave = lambda: network.remains.update({1: "filter rules of slot 1"})
        monkeypatch.setattr(devnet, "down", network.step("down", leave))
    reason = {
        "replacement": "guest boots on peer3",
        "recovery": "durable boot sequence",
        "image": "guest kernel after the restart",
        "vacancy": "still has filter rules of slot 1",
    }
    with pytest.raises(devnet.DevnetError, match=reason[failure]):
        network.qualify()
    stopped = network.calls.index("dump_logs")
    assert network.calls[stopped + 1] == "stop_network"
    assert set(network.calls[stopped + 2 :]) <= {"remains", "run"}


def test_a_validator_that_had_to_be_killed_fails_the_final_stop(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    network = FakeNetwork(tmp_path, monkeypatch)
    network.killed = True
    with pytest.raises(devnet.DevnetError, match="peer2 did not stop within 90 s.*was killed"):
        network.qualify()
    # Its logs say why, so the network is kept.
    assert network.calls[-4:] == ["graceful stop", "dump_logs", "stop_network", "remains"]
    assert f"Its files are kept in {network.target}" in capsys.readouterr().err


@pytest.mark.parametrize("failed", [False, True])
def test_the_first_signal_during_a_teardown_does_not_cut_it_short(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, failed: bool
) -> None:
    network = FakeNetwork(tmp_path, monkeypatch)
    network.while_stopping = lambda: os.kill(os.getpid(), signal.SIGTERM)
    handlers = {number: signal.getsignal(number) for number in devnet.TERMINATION_SIGNALS}
    try:
        devnet.stop_peers_when_terminated()
        if failed:
            network.recovered = health(3, 1, "a")
            network.remains = {}
            observe = network.observe

            def leave() -> list[dict]:
                network.remains = {2: "worker cgroups of slot 2"}
                return observe()

            monkeypatch.setattr(module, "observe_network", network.step("observe", leave))
            with pytest.raises(devnet.DevnetError, match="durable boot sequence"):
                network.qualify()
            assert network.commands[-1] == module.reclaim_command(network.cli, 2)
        else:
            assert network.qualify()["result"] == "passed"
            assert network.calls[-3:] == ["graceful stop", "down", "remains"]
    except KeyboardInterrupt:
        pytest.fail(f"the teardown ended after {network.calls[-1]}")
    finally:
        for number, handler in handlers.items():
            signal.signal(number, handler)
    assert not network.remains


@pytest.mark.parametrize("failure", [devnet.DevnetError("no restart"), KeyboardInterrupt()])
def test_a_failure_after_the_crash_releases_the_dead_validators_slot(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    failure: BaseException,
) -> None:
    network = FakeNetwork(tmp_path, monkeypatch)

    def restart(*_arguments: object, **_options: object) -> None:
        network.remains[2] = "worker cgroups of slot 2: ['worker-2-ab']; filter rules of slot 2: [..]"
        raise failure

    monkeypatch.setattr(module, "restart_crashed_validator", restart)
    with pytest.raises(type(failure)):
        network.qualify()
    assert network.commands == [module.reclaim_command(network.cli, 2)]
    assert network.calls.index("stop_network") < network.calls.index("run")
    assert not network.remains
    assert "No Inrou process, cgroup or filter rule is left" in capsys.readouterr().err


def test_a_slot_that_cannot_be_released_is_reported_with_the_command_that_does_it(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    network = FakeNetwork(tmp_path, monkeypatch)
    network.recovered = health(3, 1, "a")
    network.alive = {3}
    observe = network.observe

    def leave() -> list[dict]:
        network.remains = {2: "worker cgroups of slot 2", 3: "processes of slot 3"}
        return observe()

    monkeypatch.setattr(module, "observe_network", network.step("observe", leave))
    with pytest.raises(devnet.DevnetError, match="durable boot sequence"):
        network.qualify()
    assert network.remains == {3: "processes of slot 3"}
    error = capsys.readouterr().err
    assert "could not release owner slot 3: another supervisor" in error
    assert f"still has processes of slot 3. {module.reclaim_advice(network.cli, [3])}" in error
    assert "No Inrou process" not in error


def test_a_network_that_never_started_is_handled_once_by_the_devnet(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    network = FakeNetwork(tmp_path, monkeypatch)
    options = {}

    def refuse(up, **_options):
        options.update(vars(up))
        network.target.mkdir()
        devnet.fail("four peers did not converge")

    monkeypatch.setattr(devnet, "up", refuse)
    with pytest.raises(devnet.DevnetError, match="did not converge"):
        network.qualify()
    assert options["keep_failed_network"] is True
    assert "stop_network" not in network.calls and "dump_logs" not in network.calls
    assert network.target.is_dir()
    # Its teardown stops the peers, but a peer that had to be killed leaves its slot behind.
    network.commands.clear()

    def refuse_and_leave(up, **_options):
        network.remains[0] = "worker cgroups of slot 0"
        devnet.fail("four peers did not converge")

    monkeypatch.setattr(devnet, "up", refuse_and_leave)
    with pytest.raises(devnet.DevnetError, match="did not converge"):
        network.qualify()
    assert network.commands == [module.reclaim_command(network.cli, 0)]


def test_a_busy_host_is_refused_with_the_commands_that_clear_it(
    kernel: FakeKernel, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    root = tmp_path / "net"
    with pytest.raises(devnet.DevnetError) as refused:
        module.require_unused_host(kernel.host, root, tmp_path / "target", listing())
    assert "worker cgroups of slot 2" in str(refused.value) and "processes with" in str(refused.value)
    assert f"scripts/taira_devnet.py --dir {root} down" in str(refused.value)
    assert module.reclaim_advice("iroha", [2]) in str(refused.value)
    # A network of this tool without a guest is refused too: starting would stop and delete it.
    shutil.rmtree(kernel.host.proc / str(GUEST))
    shutil.rmtree(kernel.worker)
    running = {0: [812], 1: []}
    monkeypatch.setattr(devnet, "_matching_taira_processes", lambda _target: running)
    with pytest.raises(devnet.DevnetError, match=r"still runs as processes \[812\]") as refused:
        module.require_unused_host(kernel.host, root, tmp_path / "target", listing())
    assert f"scripts/taira_devnet.py --dir {root} down" in str(refused.value)
    running[0] = []
    module.require_unused_host(kernel.host, root, tmp_path / "target", listing())


def test_an_unsuitable_host_is_refused_before_anything_else(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    def refuse() -> None:
        devnet.fail("Taira Inrou V1 qualification requires Linux")

    monkeypatch.setattr(devnet, "require_inrou_qualification_host", refuse)
    evidence = tmp_path / "evidence.json"
    managed = tmp_path / "managed"
    arguments = ["--inrou-canary-dir", str(tmp_path), "--evidence", str(evidence), "--dir", str(managed)]
    assert module.main(arguments) == 1
    assert "requires Linux" in capsys.readouterr().err
    assert not evidence.exists() and not managed.exists()


def test_existing_evidence_is_never_reused(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.setattr(devnet, "require_inrou_qualification_host", lambda: None)
    evidence = tmp_path / "evidence.json"
    evidence.write_text("old\n")
    arguments = ["--inrou-canary-dir", str(tmp_path), "--evidence", str(evidence)]
    assert module.main(arguments) == 1
    assert "must name a new file" in capsys.readouterr().err
    assert evidence.read_text() == "old\n"
    assert os.listdir(tmp_path) == ["evidence.json"]


def test_images_are_prepared_only_after_the_host_and_result_path_are_accepted(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    calls = []
    record = lambda name: lambda *_arguments, **_options: calls.append(name)
    monkeypatch.setattr(devnet, "require_inrou_qualification_host", record("host"))
    monkeypatch.setattr(devnet, "managed_root", lambda path, *, create: path)
    monkeypatch.setattr(devnet, "_acquire_operation_lock", lambda _root: os.open(tmp_path, os.O_RDONLY))
    monkeypatch.setattr(devnet, "run_command", lambda command, **_options: calls.append(command[1:]))
    monkeypatch.setattr(module, "qualify", lambda _args: calls.append("qualify") or {})
    evidence = tmp_path / "evidence.json"
    arguments = ["--guest-assets-dir", "/images", "--prepare-guest-assets", "--evidence", str(evidence)]
    assert module.main(arguments) == 0
    preparer = REPO_ROOT / "scripts/ci/prepare_inrou_portable_guest_assets.py"
    assert preparer.is_file()
    assert calls == ["host", [str(preparer), "--output-dir", "/images"], "qualify"]
    calls.clear()
    assert module.main(arguments) == 1
    assert calls == ["host"]
    # The CLI runs in the repository, so a relative image directory must not reach it.
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(module, "qualify", lambda args: calls.append(args.guest_assets_dir) or {})
    assert module.main(["--guest-assets-dir", "images", "--evidence", "second.json"]) == 0
    assert calls[-1] == tmp_path / "images"
    with pytest.raises(SystemExit):
        module.main(["--inrou-canary-dir", "/c", "--prepare-guest-assets", "--evidence", "/e"])
