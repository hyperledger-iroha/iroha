"""Verify the separate /data filesystem in addition to both original host guards.

No discovery on import. The caller authenticates the Linux host, release and
native parser. The service root is /data/taira-kusd on this host. The same
directory is /taira-kusd in the device-relative field of Linux mountinfo.
"""
import hashlib
import os
from pathlib import Path
import re
import stat

from taira_kusd_capacity import ROOT, require

PARENT = Path("/data")
PLANNED = Path(ROOT)
ON_DEVICE = Path("/") / PLANNED.relative_to(PARENT)


def intersects(a, b):
    return a.is_relative_to(b) or b.is_relative_to(a)


def check(rows, *, proc_device, parent_device, parent_inode):
    """Require the measured OVH ext4 mount, excluding all alternate views of the new tree."""
    require((parent_device, parent_inode) == ("259:7", 2) and parent_device != proc_device,
            "unexpected /data identity")
    require(1 <= len(rows) <= 65536, "mount count")
    data = []
    system = []
    neighbouring = []
    nested = []
    for device, source, target, fs in rows:
        for path in source, target:
            require(path.is_absolute() and ".." not in path.parts and not str(path).startswith("//"),
                    "ambiguous mount path")
        if target == Path("/"):
            require(source == target and device == proc_device, "unexpected system root")
            system.append(device)
        elif target == PARENT:
            require(device == parent_device and source == Path("/") and fs == "ext4",
                    "not the measured full /data filesystem")
            data.append(device)
        else:
            require(not intersects(target, PLANNED), "mount shadows the proposed tree")
            if device == parent_device:
                require(fs == "ext4" and not intersects(source, ON_DEVICE)
                        and not target.is_relative_to(PARENT), "data alias intersects the deployment")
                neighbouring.append((str(source), str(target)))
            elif target.is_relative_to(PARENT):
                nested.append((device, str(source), str(target)))
            if device == proc_device:
                require(not source.is_relative_to(PLANNED), "alternate system view of the new tree")
    require(len(data) == len(system) == 1, "missing or stacked parent mount")
    require(len(neighbouring) == len(set(neighbouring)) and len(nested) == len(set(nested)),
            "duplicate /data mount inventory")
    # Do not disclose unrelated mount paths in public receipts.
    material = repr((sorted(neighbouring), sorted(nested))).encode()
    return dict(device=parent_device, inode=parent_inode, unrelated_subtrees=len(neighbouring),
                nested=len(nested), related_mounts_sha256=hashlib.sha256(material).hexdigest())


def inspect_namespace(guest, retry, proc):
    """Pair kernel-decoded fields with a second complete, identical public census."""
    proc = Path(proc)
    require(re.fullmatch(r"/proc/(self|[1-9][0-9]*)", str(proc)) is not None,
            "invalid process scope")
    ref = PARENT.lstat()
    system = Path("/").lstat()
    require(stat.S_ISDIR(ref.st_mode) and ref.st_uid == 0 and stat.S_IMODE(ref.st_mode) == 0o755
            and ref.st_dev == 66311 and ref.st_ino == 2 and ref.st_dev != system.st_dev,
            "incorrect mount parent")
    require(os.path.samestat((proc / "root").stat(), system)
            and os.path.samestat((proc / "root/data").stat(), ref), "different process root or device")
    path = proc / "mountinfo"
    raw = guest.read_bounded_proc(path, 4 * 1024**2)
    decoded = retry._retire_mount_rows(raw)
    rows = []
    for line, (device, source, target) in zip(raw.splitlines(), decoded, strict=True):
        parts = line.split()
        sep = parts.index(b"-", 6)
        require(len(parts) >= sep + 4 and parts[2] == f"{os.major(device)}:{os.minor(device)}".encode(),
                "ambiguous device record")
        rows.append((parts[2].decode("ascii"), source, target, parts[sep + 1].decode("ascii")))
    result = check(rows, proc_device=f"{os.major(system.st_dev)}:{os.minor(system.st_dev)}",
                   parent_device=f"{os.major(ref.st_dev)}:{os.minor(ref.st_dev)}", parent_inode=ref.st_ino)
    require(guest.read_bounded_proc(path, 4 * 1024**2) == raw
            and os.path.samestat(ref, PARENT.lstat())
            and os.path.samestat(ref, (proc / "root/data").stat()), "mounts changed during observation")
    return result
