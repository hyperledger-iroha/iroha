"""Retain the original physical coordinates for read-only Catalog8 checks."""
from __future__ import annotations

import ast
import contextlib
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import socket
import stat
import subprocess
import sys

import taira_update_guest as guest

RUNTIME = Path("/private/runtime/taira-public-reset")
CONFIG = Path("/srv/taira")
STATE = Path("/var/lib/taira")
UNITS = Path("/etc/systemd/system")
ROLES = tuple(f"taira-validator-{index}" for index in range(1, 5))
CATALOG_ROOT = Path("/srv/bpng-poc/network-candidates")
CATALOG_SEATS = (2, 4, 3, 1)
PROC = Path("/proc")
CATALOG_UNITS = tuple(f"taira-public-catalog8-validator-{index}.service" for index in range(1, 5))
CATALOG_BASE_PORT = 18880
JOURNALS = ("storage/blocks/canonical/blocks.hashes", "storage/kura/blocks/canonical/blocks.hashes")
# Other applications already occupy ports 8081 through 8083 on this host.
OVH_BASE_PORT = 28880


def catalog8_unit(name):
    """Read public systemd properties only. Permit the existing memory limit drop-in."""
    keys = ("Id", "LoadState", "ActiveState", "SubState", "MainPID", "ControlPID", "InvocationID",
            "FragmentPath", "DropInPaths", "NeedDaemonReload", "Job", "User", "WorkingDirectory",
            "RootDirectory", "RootImage", "BindPaths", "BindReadOnlyPaths", "PrivateMounts")
    raw = guest.command(["/usr/bin/systemctl", "show", "--all", *["--property=" + k for k in keys], name],
                        timeout=15)
    props = dict(line.split("=", 1) for line in raw.decode().splitlines())
    drop = UNITS.with_name("system.control") / (name + ".d/50-MemoryMax.conf")
    guest.need(set(props) == set(keys) and props["Id"] == name and props["LoadState"] == "loaded"
               and props["ActiveState"] == "active" and props["SubState"] == "running"
               and props["ControlPID"] == "0" and int(props["MainPID"]) > 0
               and re.fullmatch("[0-9a-f]{32}", props["InvocationID"]) and props["User"] in ("root", "")
               and props["FragmentPath"] == str(UNITS / name) and props["DropInPaths"] in ("", str(drop))
               and props["NeedDaemonReload"] == props["PrivateMounts"] == "no"
               and not any(props[k] for k in ("Job", "RootDirectory", "RootImage", "BindPaths"))
               and not any(str(p) in props["BindReadOnlyPaths"] for p in (CONFIG, STATE, RUNTIME)),
               f"unexpected Catalog8 service binding for {name}")
    guest.stamp(UNITS / name)
    if props["DropInPaths"]:
        guest.stamp(drop)
    return props


def catalog8_mounts(process, base=None, index=None):
    """Reject filesystem aliases between the retained BPNG service and the native roots."""
    import taira_retry as native

    # Catalog8 masks the three other seats and its runtime signer directory
    # inside this peer's namespace, and binds this seat's own writable paths onto
    # themselves. The host has no such exceptions.
    masks, own = set(), set()
    if base is not None:
        seat = base / f"beacon/seat-{CATALOG_SEATS[index]}"
        own = {seat, seat / "live.toml", seat / "iroha-global-beacon-partial-signer-v1.norito",
               base / f"network/runtime/taira-runtime-signers/peer{index}.private_key",
               base / f"network/state/peer{index}", base / f"network/storage/peer{index}",
               base / f"network/storage/peer{index}-sumeragi-bodies"}
        masks.add((Path("/"), base / "network/runtime/taira-runtime-signers"))
        for i, seat in enumerate(CATALOG_SEATS):
            if i != index:
                for path in (f"beacon/seat-{seat}", f"network/state/peer{i}", f"network/storage/peer{i}",
                             f"network/storage/peer{i}-sumeragi-bodies"):
                    masks.add((Path("/systemd/inaccessible/dir"), base / path))
    mounts = guest.read_bounded_proc(process / "mountinfo", 4 * 1024**2)
    for device, source, target in native._retire_mount_rows(mounts):
        if source == target == Path("/") or (source, target) in masks:
            continue
        if source == target and target in own and device == target.lstat().st_dev:
            continue
        for root in (CONFIG, STATE, RUNTIME, CATALOG_ROOT):
            guest.need(not (target.is_relative_to(root) or root.is_relative_to(target)
                            or source.is_relative_to(root)), "Catalog8 mount overlaps a deployment root")


def catalog8_peer(index, name):
    """Bind one original running peer to its own binary, working directory and held Kura store."""
    props = catalog8_unit(name)
    pid = int(props["MainPID"])
    process = PROC / str(pid)
    cwd = Path(props["WorkingDirectory"])
    base = cwd.parents[2]
    peer = f"peer{index}"
    guest.need(base.parent == CATALOG_ROOT and re.fullmatch("[A-Za-z0-9][A-Za-z0-9_-]{0,127}", base.name)
               and cwd == base / "network/state" / peer and os.readlink(process / "cwd") == str(cwd)
               and guest.stamp(process, True)[3] == 0 and os.readlink(process / "root") == "/",
               f"unexpected Catalog8 working directory for {name}")
    catalog8_mounts(process, base, index)
    executable = Path(os.readlink(process / "exe"))
    release = re.fullmatch("([0-9a-f]{40})-([0-9a-f]{64})", executable.parents[1].name)
    config = base / f"beacon/seat-{CATALOG_SEATS[index]}/live.toml"
    argv = [str(executable), "--config", str(config), "--sora", ""]
    guest.need(release and executable == base / "releases" / release[0] / "bin/iroha3d_taira"
               and guest.read_bounded_proc(process / "cmdline", 4096) == "\0".join(argv).encode()
               and os.path.samefile(process / "exe", executable) and guest.native_digest(executable) == release[2],
               f"unexpected Catalog8 executable or launch parameters for {name}")
    guest.stamp(cwd, True)
    guest.stamp(config)
    storage = base / "network/storage"
    lock = storage / peer / ".kura.lock"
    guest.stamp(lock)
    held = False
    with os.scandir(process / "fd") as descriptors:
        for count, fd in enumerate(descriptors):
            guest.need(count < 65536, "unbounded Catalog8 descriptors")
            try:
                target = os.readlink(fd.path)
            except FileNotFoundError:
                continue  # Transient sockets can close during the census.
            guest.need(not any(Path(target).is_relative_to(root) for root in (STATE, CONFIG, RUNTIME)),
                       "Catalog8 process references a native Taira path")
            if target == str(lock) and os.path.samefile(fd.path, lock):
                held = True
    guest.need(held, f"Catalog8 peer {index} does not hold its own Kura store")
    guest.STATE_ROOT = storage
    guest.need(guest.native_kura_hash(peer, 1) == guest.ORIGINAL_TAIRA[5:69].lower(),
               "Catalog8 retained genesis differs")
    guest.public_identity(index, expected_commit=release[1])
    guest.need(catalog8_unit(name) == props, "Catalog8 process changed during observation")
    return [str(base), release[0], pid, props["InvocationID"]]


def retained_catalog8():
    """Prove that the complete original network runs apart from the native seats."""
    missing = [name for name in CATALOG_UNITS if not os.path.lexists(UNITS / name)]
    guest.need(not missing, "the original BPNG network must keep running, but its unit files are missing: "
               + ", ".join(missing))
    catalog8_mounts(PROC / "self")
    # The probe and Kura readers normally use the native deployment's coordinates.
    names = ("ROLES", "PORTS", "NETWORK", "STATE_ROOT", "KURA_HASH_JOURNAL")
    saved = {name: getattr(guest, name, None) for name in names}
    try:
        guest.ROLES = tuple(f"peer{i}" for i in range(4))
        guest.PORTS, guest.NETWORK = guest.ORIGINAL_PORTS, guest.ORIGINAL_TAIRA
        guest.KURA_HASH_JOURNAL = "blocks/canonical/blocks.hashes"
        rows = [catalog8_peer(i, name) for i, name in enumerate(CATALOG_UNITS)]
    finally:
        for name, value in saved.items():
            setattr(guest, name, value)
    guest.need(len({tuple(row[:2]) for row in rows}) == 1 and len({row[2] for row in rows}) == 4,
               "inconsistent Catalog8 cohort")
    return rows
