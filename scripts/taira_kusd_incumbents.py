"""Read-only incumbent snapshot for the isolated Taira capacity check.

The operator supplies the authenticated taira_deploy_host module in a dedicated
single-threaded process. Its guest helpers temporarily use module globals.
Pass the first result's validators mapping as anchors on subsequent calls.
No Iroha checkout, command runner or deployment entry point is loaded here.
"""

from contextlib import contextmanager
import hashlib
import os
from pathlib import Path
import re

import taira_kusd_capacity as c


CONFIG = Path("/srv/taira")
STATE = Path("/var/lib/taira")
RUNTIME = Path("/private/runtime/taira-public-reset")
CATALOG = Path("/srv/bpng-poc/network-candidates")
UNITS = Path("/etc/systemd/system")
PROC = Path("/proc")
HASHES = "blocks/canonical/blocks.hashes"
JOURNALS = ("storage/" + HASHES, "storage/kura/" + HASHES)
ROLES = {"native": tuple(f"taira-validator-{i + 1}" for i in range(4)),
         "catalog8": tuple(f"peer{i}" for i in range(4))}


@contextmanager
def _coordinates(guest):
    names = ("ROLES", "PORTS", "NETWORK", "STATE_ROOT", "KURA_HASH_JOURNAL")
    absent = object()
    prior = {name: getattr(guest, name, absent) for name in names}
    try:
        yield
    finally:
        for name, value in prior.items():
            if value is absent:
                if hasattr(guest, name):
                    delattr(guest, name)
            else:
                setattr(guest, name, value)


def _exists(path):
    try:
        path.lstat()
    except FileNotFoundError:
        return False
    return True


def _public_unit(guest, fragment, unit):
    """Read only the already stamped, size-bounded public systemd fragment."""
    fd = os.open(fragment, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as stream:
        c.require(guest.metadata(os.fstat(fd)) == unit, "public unit was replaced")
        return stream.read(unit[6] + 1)


def _native(guest, role, process, fragment, digests):
    """Bind the public launcher to its selected or maintained daemon."""
    unit = guest.stamp(fragment)
    c.require(0 < unit[6] <= 128 * 1024, "unexpected public unit size")
    raw = _public_unit(guest, fragment, unit)
    c.require(len(raw) == unit[6] and guest.stamp(fragment) == unit, "unit changed")
    cmd = guest.unit_command(raw)
    current = CONFIG / role / "current"
    target = os.readlink(current)
    release = Path(target).name
    c.digest(release, "selected commit", 40)
    c.require(target == str(current.parent / "releases" / release), "unknown native selector")
    guest.stamp(Path(target), True)
    c.require(type(cmd) is list and len(cmd) == 4 and cmd[1] == "--config" and cmd[3] == "--sora"
              and cmd[2] in (str(current / "config/beacon.toml"), str(current / "config/config.toml")),
              "unexpected native launcher")
    initial = cmd[0] == str(current / "bin/iroha3d_taira")
    operation = None
    if initial:
        executable, commit = Path(target) / "bin/iroha3d_taira", release
    else:
        match = re.fullmatch(str(RUNTIME) + r"/release-([0-9a-f]{40})-(update-[0-9a-f]{32})/bin/iroha3d_taira",
                             cmd[0])
        c.require(match, "unknown native update path")
        commit, operation = match.groups()
        executable = Path(cmd[0])
    actual = guest.read_bounded_proc(process / "cmdline", 4096)
    expected = ("\0".join(cmd) + "\0").encode()
    first_boot = (initial and actual == expected + b"--sumeragi-assert-fresh-key\0"
                  and not _exists(STATE / role / "sumeragi-first-boot"))
    c.require((actual == expected or first_boot) and os.readlink(process / "cwd") == str(STATE / role)
              and os.readlink(process / "root") == "/", "native process binding changed")
    guest.stamp(process, True)
    journals = [path for path in JOURNALS if _exists(STATE / role / path)]
    c.require(len(journals) == 1, "expected one canonical native Kura journal")
    stamp = tuple(guest.stamp(executable))
    if (executable, stamp) not in digests:
        digests[executable, stamp] = guest.native_digest(executable)
    identity = (release, Path(cmd[2]).name, operation)
    return (STATE, journals[0], identity, commit, executable, digests[executable, stamp],
            hashlib.sha256(raw).hexdigest(), {fragment: unit, executable: list(stamp)}, {current: target})


def _catalog(guest, retained, props, fragment):
    base, release, pid, invocation = retained
    c.require(c.count(pid, "Catalog8 PID") == int(props["MainPID"])
              and invocation == props["InvocationID"], "changed Catalog8 process")
    root = Path(base)
    c.require(root.parent == CATALOG and str(root) == base
              and re.fullmatch("[A-Za-z0-9][A-Za-z0-9_-]{0,127}", root.name),
              "unknown Catalog8 selection")
    commit, sha = release.split("-")
    c.digest(commit, "Catalog8 commit", 40)
    c.digest(sha, "Catalog8 binary")
    executable = root / "releases" / release / "bin/iroha3d_taira"
    files = {fragment: guest.stamp(fragment), executable: guest.stamp(executable)}
    unit = guest.native_digest(fragment)
    c.digest(unit, "Catalog8 unit")
    if props["DropInPaths"]:
        drop = UNITS.with_name("system.control") / (fragment.name + ".d/50-MemoryMax.conf")
        c.require(str(drop) == props["DropInPaths"], "unrecognized Catalog8 drop-in")
        files[drop] = guest.stamp(drop)
        extra = guest.native_digest(drop)
        c.digest(extra, "Catalog8 memory limit")
        unit = c.canonical_sha256({"fragment": unit, "50-MemoryMax.conf": extra})
    return root / "network/storage", HASHES, (base, release), commit, executable, sha, unit, files, {}


def _held(guest, expected):
    """Check Linux exclusive whole-file lock owners, not just open descriptors."""
    raw = guest.read_bounded_proc(PROC / "locks", 1024 * 1024)
    actual = set()
    for line in raw.splitlines():
        fields = line.split()
        if (len(fields) == 8 and fields[1:4] == [b"FLOCK", b"ADVISORY", b"WRITE"]
                and fields[6:] == [b"0", b"EOF"]):
            major, minor, inode = fields[5].split(b":")
            actual.add((int(fields[4]), int(major, 16), int(minor, 16), int(inode)))
    c.require(len(expected) == 8 and expected <= actual, "incumbent Kura lock is not held")


def observe(host, anchors=None):
    """Read both complete cohorts or raise. This function cannot authorize deployment."""
    guest = host.guest
    if anchors is not None:
        c.fields(anchors, c.INCUMBENTS, "prior validators")
    rows, heights, digests = {}, {}, {}
    files, links, journals, states = {}, {}, {}, {}
    locks, stores, invocations, pids = set(), {}, set(), set()
    with _coordinates(guest):
        catalog = host.retained_catalog8()
        c.require(len(catalog) == 4, "incomplete Catalog8 observation")
        for group in ("catalog8", "native"):
            names = [name for name, (kind, _) in c.INCUMBENTS.items() if kind == group]
            guest.ROLES = ROLES[group]
            guest.PORTS = tuple(c.INCUMBENTS[name][1] for name in names)
            guest.NETWORK = c.NETWORKS[group]
            systemd = host.catalog8_unit if group == "catalog8" else guest.systemd
            cohort = set()
            for i, name in enumerate(names):
                props = systemd(name)
                fragment = UNITS / name
                c.require(props["ActiveState"] == "active" and props["SubState"] == "running"
                          and props["ControlPID"] == "0" and props["FragmentPath"] == str(fragment),
                          "incumbent is not running its public unit")
                pid = c.count(int(props["MainPID"]), "main PID")
                process, role = PROC / str(pid), guest.ROLES[i]
                invocation = props["InvocationID"]
                c.digest(invocation, "invocation", 32)
                invocations.add(invocation)
                pids.add(pid)
                states[name] = systemd, props
                observed = (_catalog(guest, catalog[i], props, fragment) if group == "catalog8"
                            else _native(guest, role, process, fragment, digests))
                root, journal, identity, commit, exe, sha, unit, pinned, selectors = observed
                cohort.add((root, journal, identity, commit, sha))
                c.digest(commit, "running commit", 40)
                c.digest(sha, "running binary")
                c.require(os.path.samefile(process / "exe", exe), "running executable differs")
                links.update(selectors)
                links[process / "exe"] = str(exe)
                for path, stamp in pinned.items():
                    c.require(files.setdefault(path, stamp) == stamp, "running files changed")
                guest.STATE_ROOT, guest.KURA_HASH_JOURNAL = root, journal
                hashes = root / role / journal
                store = hashes.parents[2]
                device, inode = guest.stamp(store, True)[:2]
                c.count(device, "device", 0)
                c.count(inode, "inode")
                stores[store] = (device, inode)
                lock = store / ".kura.lock"
                files[lock] = guest.stamp(lock)
                dev, number = files[lock][:2]
                locks.add((pid, os.major(dev), os.minor(dev), number))
                journals[hashes] = guest.stamp(hashes)
                c.require(guest.native_kura_hash(role, 1) == guest.NETWORK[5:69].lower(),
                          "incumbent genesis differs")
                public = guest.public_identity(i, expected_commit=commit)
                c.require(public["commit"] == commit and public["network_id"] == guest.NETWORK,
                          "unexpected incumbent public identity")
                heights[name] = c.count(public["height"], "committed height")
                rows[name] = dict(network_id=guest.NETWORK, port=guest.PORTS[i], active=True,
                                  invocation_id=invocation, unit_sha256=unit, release_sha256=sha,
                                  storage_device=device, storage_inode=inode, store_held=True)
            c.require(len(cohort) == 1, "inconsistent incumbent release or storage layout")
            minimum = min(heights[name] for name in names)
            height = (minimum if anchors is None
                      else c.count(anchors[names[0]]["anchor_height"], "prior height"))
            c.require(height <= minimum, "incumbent ledger regressed")
            hashes = [guest.native_kura_hash(role, height) for role in guest.ROLES]
            c.digest(hashes[0], "anchor hash")
            c.require(len(set(hashes)) == 1 and (height != 1 or hashes[0] == guest.NETWORK[5:69].lower()),
                      "incumbent histories disagree")
            for name in names:
                rows[name].update(anchor_height=height, anchor_hash=hashes[0])

        c.require(len(set(stores.values())) == len(pids) == len(invocations) == len(rows) == 8,
                  "duplicate or missing incumbent")
        _held(guest, locks)
        for path, identity in stores.items():
            c.require(tuple(guest.stamp(path, True)[:2]) == identity, "incumbent Kura store changed")
        for path, stamp in files.items():
            c.require(guest.stamp(path) == stamp, "incumbent file changed")
        for path, stamp in journals.items():
            after = guest.stamp(path)
            c.require(after[:6] == stamp[:6] and after[6] >= stamp[6], "incumbent Kura journal changed")
        for path, target in links.items():
            c.require(os.readlink(path) == target, "incumbent selector or executable changed")
        for name, (systemd, props) in states.items():
            c.require(systemd(name) == props, "incumbent service changed")
    if anchors is not None:
        c.require(c.canonical_sha256(rows) == c.canonical_sha256(anchors),
                  "incumbent baseline changed")
    return {"validators": rows, "heights": heights}
