"""Synthetic proof projections only. No host files, subprocesses or network."""

from copy import deepcopy
import io
import json
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import taira_kusd_capacity as c
import taira_kusd_incumbents as m


class Fixture:
    def __init__(self, updated=False, journal=m.JOURNALS[0]):
        self.catalog, self.locks, self.probes = [], [], []
        self.units, self.links, self.proc, self.stamps = {}, {}, {}, {}
        self.props, self.commits, self.tips, self.hashes = {}, {}, {}, {}
        self.drop_hash = "a" * 64
        self.guest = SimpleNamespace(
            STATE_ROOT=object(), PORTS=(9,), NETWORK="untouched", systemd=self.systemd,
            native_kura_hash=self.kura, public_identity=self.public,
            native_digest=self.digest, unit_command=json.loads, stamp=self.stamp, metadata=self.stamp,
            read_bounded_proc=self.read_proc)
        self.original = vars(self.guest).copy()
        for n, (name, (group, port)) in enumerate(c.INCUMBENTS.items()):
            i, pid = n % 4, 700 + n
            invocation = f"{pid:032x}"
            role = m.ROLES[group][i]
            process = m.PROC / str(pid)
            fragment = m.UNITS / name
            self.props[name] = dict(ActiveState="active", SubState="running", ControlPID="0",
                                    MainPID=str(pid), FragmentPath=str(fragment),
                                    InvocationID=invocation, DropInPaths="")
            if group == "catalog8":
                root = m.CATALOG / "candidate"
                commit = "1" * 40
                release = commit + "-" + "c" * 64
                self.catalog.append([str(root), release, pid, invocation])
                exe = root / "releases" / release / "bin/iroha3d_taira"
                hashes = root / "network/storage" / role / m.HASHES
                self.units[fragment] = b"public"
            else:
                current = m.CONFIG / role / "current"
                selected = m.CONFIG / role / "releases" / ("2" * 40)
                self.add(selected)
                self.links[current] = str(selected)
                commit = ("3" if updated else "2") * 40
                if updated:
                    exe = m.RUNTIME / f"release-{commit}-update-{'e' * 32}" / "bin/iroha3d_taira"
                    command = exe
                else:
                    exe, command = selected / "bin/iroha3d_taira", current / "bin/iroha3d_taira"
                cmd = [str(command), "--config", str(current / "config/beacon.toml"), "--sora"]
                self.units[fragment] = json.dumps(cmd).encode()
                self.proc[process / "cmdline"] = ("\0".join(cmd) + "\0").encode()
                self.links[process / "cwd"] = str(m.STATE / role)
                self.links[process / "root"] = "/"
                hashes = m.STATE / role / journal
                self.add(process)
            self.add(fragment, len(self.units[fragment]))
            self.add(exe)
            self.links[process / "exe"] = str(exe)
            self.commits[port] = commit
            self.tips[port] = 90 + n
            self.add(hashes)
            store = hashes.parents[2]
            self.add(store)
            lock = store / ".kura.lock"
            self.add(lock)
            inode = self.stamps[lock][1]
            self.locks.append(f"{n}: FLOCK ADVISORY WRITE {pid} 08:01:{inode} 0 EOF")
            self.hashes[hashes] = {1: c.NETWORKS[group][5:69].lower()}

    def add(self, path, size=100):
        self.stamps.setdefault(path, [1, 10 + len(self.stamps), 0, 0, 0, 1, size, 0, 0])

    def stamp(self, path, directory=False):
        return self.stamps[path].copy()

    def read_proc(self, path, limit):
        if path == m.PROC / "locks":
            return "\n".join(self.locks).encode()
        return self.proc[path]

    def digest(self, path):
        if path.name == "50-MemoryMax.conf":
            return self.drop_hash
        return "f" * 64

    def systemd(self, name):
        return self.props[name].copy()

    catalog8_unit = systemd

    def retained_catalog8(self):
        self.guest.ROLES = ("overwritten",)
        self.guest.STATE_ROOT = None
        return deepcopy(self.catalog)

    def kura(self, role, height):
        guest = self.guest
        path = guest.STATE_ROOT / role / guest.KURA_HASH_JOURNAL
        return self.hashes[path].get(height, f"{height:064x}")

    def public(self, index, *, expected_commit):
        port = self.guest.PORTS[index]
        self.probes.append(port)
        return dict(commit=self.commits[port], height=self.tips[port], network_id=self.guest.NETWORK)

    def observe(self, anchors=None):
        fake_os = SimpleNamespace(readlink=self.links.__getitem__, O_RDONLY=0, O_NOFOLLOW=1,
                                  O_NONBLOCK=2, O_CLOEXEC=4, open=lambda path, flags: path,
                                  fdopen=lambda path, mode: io.BytesIO(self.units[path]),
                                  fstat=lambda path: path,
                                  path=SimpleNamespace(samefile=lambda link, exe: self.links[link] == str(exe)),
                                  major=lambda dev: 8, minor=lambda dev: 1)
        with patch.object(m, "os", fake_os), patch.object(m, "_exists", self.stamps.__contains__):
            return m.observe(self, anchors)


class Incumbents(unittest.TestCase):
    def test_current_and_maintained_match_capacity(self):
        for updated, journal in ((False, m.JOURNALS[0]), (True, m.JOURNALS[1])):
            host = Fixture(updated, journal)
            if not updated:
                host.proc[m.PROC / "704/cmdline"] += b"--sumeragi-assert-fresh-key\0"
            first = host.observe()
            self.assertEqual(host.probes, [port for _, port in c.INCUMBENTS.values()])
            self.assertEqual(host.original, vars(host.guest))
            self.assertEqual({v["anchor_height"] for v in first["validators"].values()}, {90, 94})
            host.tips = {p: h + 13 for p, h in host.tips.items()}
            later = host.observe(first["validators"])
            self.assertNotEqual(first["heights"], later["heights"])
            routes = {p: dict(network_id=c.NETWORKS[g], route_sha256="f" * 64) for p, g in c.ROUTES.items()}
            c.preservation(dict(routes=routes, validators=first["validators"]),
                           dict(incumbents=dict(routes=routes, validators=later["validators"]),
                                heights=later["heights"]))

    def test_reject_bad_bindings(self):
        unit = "iroha3d-taira-validator-1.service"
        root = m.STATE / "taira-validator-1"
        for change in (
            lambda h: h.catalog.pop(),
            lambda h: h.catalog[0].__setitem__(2, 701),
            lambda h: h.props[unit].update(SubState="failed"),
            lambda h: h.links.update({m.PROC / "704/exe": "/other/daemon"}),
            lambda h: h.links.update({m.CONFIG / "taira-validator-1/current": "/other/" + "2" * 40}),
            lambda h: h.proc.update({m.PROC / "704/cmdline": b"different\0"}),
            lambda h: h.add(root / m.JOURNALS[1]),
            lambda h: h.stamps.update({root / "storage": h.stamps[m.STATE / "taira-validator-2/storage"]}),
            lambda h: h.locks.pop(),
            lambda h: h.locks.__setitem__(4, h.locks[4].replace("WRITE 704", "WRITE 705")),
            lambda h: h.hashes[root / m.JOURNALS[0]].update({1: "f" * 64}),
            lambda h: h.hashes[root / m.JOURNALS[0]].update({94: "f" * 64}),
            lambda h: h.commits.update({28880: "3" * 40}),
            lambda h: h.tips.update({18880: False}),
        ):
            with self.subTest(change=change):
                host = Fixture()
                change(host)
                with self.assertRaises(ValueError):
                    host.observe()
                self.assertEqual(host.original, vars(host.guest))

    def test_prior_anchor_and_unit_drift(self):
        host = Fixture()
        name = next(iter(host.props))
        drop = m.UNITS.with_name("system.control") / (name + ".d/50-MemoryMax.conf")
        host.props[name]["DropInPaths"] = str(drop)
        host.add(drop)
        baseline = host.observe()["validators"]
        host.drop_hash = "b" * 64
        with self.assertRaisesRegex(ValueError, "baseline"):
            host.observe(baseline)
        host.drop_hash = "a" * 64
        host.tips[28883] = 93
        with self.assertRaisesRegex(ValueError, "regressed"):
            host.observe(baseline)
        host.tips[28883] = 110
        for hashes in host.hashes.values():
            hashes[94] = "f" * 64
        with self.assertRaisesRegex(ValueError, "baseline"):
            host.observe(baseline)
        del baseline[name]
        with self.assertRaisesRegex(ValueError, "prior validators"):
            host.observe(baseline)

    def test_mid_observation_restart_restores_guest(self):
        host = Fixture()
        original = host.guest.public_identity

        def restarted(index, **kwargs):
            if host.guest.PORTS[index] == 28883:
                host.props["iroha3d-taira-validator-1.service"]["InvocationID"] = "4" * 32
            return original(index, **kwargs)

        with patch.object(host.guest, "public_identity", restarted):
            with self.assertRaisesRegex(ValueError, "service changed"):
                host.observe()
        self.assertEqual(host.original, vars(host.guest))


if __name__ == "__main__":
    unittest.main()
