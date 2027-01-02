"""Synthetic observations only. Run from this directory with python3 -B -m unittest."""

from copy import deepcopy
import io
import json
import unittest
from unittest.mock import patch

import taira_kusd_capacity as c


def observation():
    """Executable schema example. Measurements are fictional and unsuitable for a real check."""
    root, mib = c.ROOT, c.MIB
    binary = {name: i * mib for i, name in enumerate(c.BINARIES.values(), 1)}
    roles = [dict(slug=f"taira-validator-{i}", role=role,
                  bytes=binary[c.BINARIES[role]] if role in c.BINARIES else mib)
             for i in range(1, 5)
             for role in (*c.BINARIES, "config", "genesis", "genesis_hash", "validator_unit")]
    roles.extend([dict(slug="taira-edge", role="iroha_cli", bytes=binary["iroha"]),
                  dict(slug="taira-edge", role="edge_config", bytes=mib)])
    logical = sum(r["bytes"] for r in roles)

    def bound(size, files, dirs):
        return dict(bytes=size + files * 4095 + dirs * 4096, inodes=files + dirs)

    a, e = bound(logical, 54, 64), bound(3 * mib, 2, 8)
    v = {key: a[key] - e[key] for key in e}
    s = bound(20 * mib, 11, 22)
    p = bound((20 + 608 + 1) * mib, 300 + 32, 64)
    r = bound(160 * mib, 85, 68)
    h = dict(bytes=2 * c.GIB, inodes=16384)
    peak = {k: 3 * a[k] + 2 * s[k] + 4 * p[k] + 4 * r[k] + h[k] for k in a}
    d = dict(schema="taira.disk-derivation.v1", commit="c" * 40, qualification_scope="full_inrou",
             formula="3A + 2S + 4P + 4R + 2 GiB guest headroom", artifacts=a, stage=s, per_store=p,
             per_replica_runtime=r, artifact_role_sizes=roles, artifact_logical_bytes=logical,
             stage_logical_bytes=20 * mib, chunk_count_upper_bound=300, chunk_min_bytes=65536,
             native_sf1_manifest_bindings=dict(bundle="1" * 64, guest="2" * 64, discovery="3" * 64),
             store_metadata_and_temporary_bytes=608 * mib, runtime_guest_bytes=10 * mib,
             runtime_all_lease_maxima_bytes=100 * mib, runtime_ephemeral_bytes=0,
             runtime_bundle_unpacked_bytes=mib, config_per_role_bytes_bound=mib,
             required_bytes=peak["bytes"], required_inodes=peak["inodes"],
             requires_completed_transfer_before_admission=True, existing_inputs_credited=False,
             secret_contents_read=False, free_space_observed=False, reservation_created=False)
    rows = [dict(path=root + suffix, label=name, **value) for suffix, name, value in (
        ("/coordinator", "coordinator artifact snapshot", a),
        ("/upload", "per-role artifact uploads", v), ("/installed", "per-role installed artifacts", v),
        ("/edge", "edge artifact uploads", e), ("/edge", "edge installed artifacts", e),
        ("/coordinator", "coordinator Inrou stage snapshot", s),
        ("/upload", "host-scoped Inrou stage upload", s), ("", "guest filesystem headroom", h))]
    for row in rows:
        if row["label"].startswith("edge "):
            row["path"] = c.EDGE_SERVICE
    for i in range(1, 5):
        rows.append(dict(path=f"{root}/store/{i}", label=f"preseed store {i}", **p))
        rows.append(dict(path=f"{root}/run/{i}", label=f"runtime replica {i}", **r))
    baseline = dict(
        routes={port: dict(network_id=c.NETWORKS[group], route_sha256="f" * 64)
                for port, group in c.ROUTES.items()},
        validators={name: dict(active=True, store_held=True, invocation_id=f"{i:032x}",
                               network_id=c.NETWORKS[group], port=port, unit_sha256="d" * 64,
                               release_sha256="e" * 64, storage_device=1, storage_inode=i,
                               anchor_height=20, anchor_hash=("a" if group == "native" else "b") * 64)
                    for i, (name, (group, port)) in enumerate(c.INCUMBENTS.items(), 1)})
    extra = {key: dict(path=root, measured_bytes=64 * mib, bytes=80 * mib, inodes=20)
             for key in ("release_import", "deploy_logs", "validator_logs", "ledger", "units", "edge")}
    extra["units"]["path"] = "/etc/systemd/system"
    extra["edge"]["path"] = c.EDGE_CONFIG
    plan = dict(host_id="a" * 64, commit=d["commit"], build_receipt_sha256="b" * 64,
                binary_bytes=binary, root=root, edge=9445, baseline=baseline, derivation=d,
                guest_plan=dict(schema="taira.disk-capacity.plan.v1", allocations=rows), extra=extra,
                validators={name: dict(torii=25880 + i, p2p=25337 + i, cpu_quota_percent=100,
                                       memory_max_bytes=8 * c.GIB) for i, name in enumerate(c.UNITS)})
    targets = {row["path"]: ("8:1" if row["path"].startswith(root) else "8:2")
               for row in [*rows, *extra.values()]}
    targets[c.EDGE_HOME] = "8:2"
    sample = dict(host_id=plan["host_id"], start=101, end=102, os="linux", arch="x86_64", kvm_api=12,
                  root=root, root_status="absent", edge_status="unclaimed",
                  parent=dict(realpath="/data", device="8:1", writable=True, alias_free=True),
                  ports={str(port): "free" for port in (*range(25880, 25884), *range(25337, 25341), 9445)},
                  units=dict.fromkeys(c.UNITS, "absent-and-unloaded"),
                  incumbents=deepcopy(baseline), heights=dict.fromkeys(c.INCUMBENTS, 22),
                  targets=targets, cpu_millicores=dict(total=16000, available=8000, protected=12000),
                  memory_bytes=dict(total=128 * c.GIB, available=32 * c.GIB, protected=80 * c.GIB),
                  filesystems={"8:1": dict(fragment_bytes=4096, available_bytes=peak["bytes"] + 320 * mib - 2 * e["bytes"],
                                           available_inodes=peak["inodes"] + 80 - 2 * e["inodes"],
                                           protected_bytes=0, protected_inodes=0),
                               "8:2": dict(fragment_bytes=4096, available_bytes=160 * mib + 2 * e["bytes"],
                                           available_inodes=40 + 2 * e["inodes"],
                                           protected_bytes=0, protected_inodes=0)})
    return dict(schema="tonswap.taira-dual.capacity.v1", plan=plan, sample=sample)


class Tests(unittest.TestCase):
    def setUp(self):
        self.obj = observation()
        self.plan, self.sample = self.obj["plan"], self.obj["sample"]

    def check(self, pin=None):
        return c.evaluate(self.obj, plan_sha256=pin or c.canonical_sha256(self.plan), since=100, through=104)

    def test_exact_capacity_no_authority(self):
        before = deepcopy(self.obj)
        result = self.check()
        self.assertTrue(result["capacity_and_isolation_ok"])
        self.assertFalse(result["deployment_authorized"])
        self.assertEqual(before, self.obj)
        for dev, amounts in result["required_by_device"].items():
            for key, n in amounts.items():
                self.assertEqual(n, self.sample["filesystems"][dev]["available_" + key])

    def test_host_resources(self):
        self.sample["cpu_millicores"]["protected"] += 1
        self.sample["memory_bytes"]["available"] -= 1
        self.sample["filesystems"]["8:2"]["available_inodes"] -= 1
        self.sample["filesystems"]["8:1"]["available_bytes"] -= 1
        result = self.check()
        self.assertFalse(result["capacity_and_isolation_ok"])
        self.assertEqual(len(result["errors"]), 4)

    def test_no_cross_mount_credit(self):
        self.sample["filesystems"]["8:2"]["available_bytes"] -= 1
        self.sample["filesystems"]["8:1"]["available_bytes"] += c.GIB
        self.assertFalse(self.check()["capacity_and_isolation_ok"])

    def test_disk_protection_and_journal_on_another_device(self):
        self.sample["filesystems"]["8:1"]["protected_inodes"] = 1
        self.sample["filesystems"]["8:2"]["protected_bytes"] = 1
        self.assertEqual(len(self.check()["errors"]), 2)
        self.plan["extra"]["validator_logs"]["path"] = "/var/log/journal"
        self.sample["targets"]["/var/log/journal"] = "8:2"
        result = self.check()
        self.assertFalse(result["capacity_and_isolation_ok"])
        self.assertEqual(result["required_by_device"]["8:2"]["bytes"],
                         self.sample["filesystems"]["8:2"]["available_bytes"] + 80 * c.MIB)
        self.assertTrue(all("8:2" in msg for msg in result["errors"]))

    def test_native_edge_on_owner_device(self):
        rows = self.plan["guest_plan"]["allocations"]
        for edge in [row for row in rows if row["label"].startswith("edge ")]:
            edge["path"] = c.ROOT + "/edge"
            with self.assertRaises(ValueError):
                self.check()
            edge["path"] = c.EDGE_SERVICE
        self.sample["targets"][c.EDGE_HOME] = "8:1"
        with self.assertRaises(ValueError):
            self.check()
        self.sample["targets"][c.EDGE_HOME] = "8:2"
        self.plan["extra"]["edge"]["path"] = "/etc/nginx/conf.d"
        with self.assertRaises(ValueError):
            self.check()

    def test_stale_plan(self):
        pin = c.canonical_sha256(self.plan)
        self.plan["build_receipt_sha256"] = "2" * 64
        with self.assertRaisesRegex(ValueError, "digest mismatch"):
            self.check(pin)

    def test_missing_measurements(self):
        for row, name in [(self.plan["extra"]["deploy_logs"], "measured_bytes"),
                          (self.plan["extra"], "validator_logs"),
                          (self.plan["binary_bytes"], "iroha"), (self.sample["ports"], "9445"),
                          (self.plan["derivation"], "per_replica_runtime"),
                          (self.sample["units"], c.UNITS[0])]:
            with self.subTest(field=name), patch.dict(row):
                del row[name]
                with self.assertRaises(ValueError):
                    self.check()

    def test_reject_incompatible_or_conflicting_observations(self):
        plan, sample = self.plan, self.sample
        d, copies = plan["derivation"], plan["guest_plan"]["allocations"]
        live = sample["incumbents"]
        for row, field, value in [
            (sample, "start", 99), (sample, "end", 105), (sample, "host_id", "4" * 64),
            (sample, "kvm_api", 1), (sample, "root_status", "present"),
            (sample["parent"], "alias_free", False), (sample, "edge_status", "claimed"),
            (plan, "root", "/data/taira"), (plan, "edge", 9444),
            (sample["units"], c.UNITS[1], "loaded"), (sample["ports"], "9445", "occupied"),
            (sample["ports"], "25337", "unknown"), (sample["ports"], "25883", "bound"),
            (plan["validators"][c.UNITS[0]], "torii", 18880),
            (plan["validators"][c.UNITS[1]], "p2p", 25337),
            (plan["validators"][c.UNITS[2]], "memory_max_bytes", c.GIB),
            (plan["validators"][c.UNITS[3]], "cpu_quota_percent", True),
            (plan["extra"]["validator_logs"], "bytes", c.MIB),
            (d, "qualification_scope", "core_testnet"), (d, "required_bytes", 1),
            (d, "commit", "8" * 40), (d["artifact_role_sizes"][0], "bytes", 1111),
            (copies[1], "inodes", True), (copies[-1], "path", copies[-2]["path"]),
            (copies[-2], "path", c.ROOT + "/../existing"), (copies[-1], "bytes", c.MAX + 1),
            (sample["targets"], copies[-1]["path"], "8:2"),
            (sample["heights"], next(iter(c.INCUMBENTS)), 19),
            (live["routes"]["9444"], "network_id", c.NETWORKS["native"]),
            (live["routes"]["443"], "route_sha256", "7" * 64),
            (live["validators"][next(iter(c.INCUMBENTS))], "storage_inode", 55),
            (live["validators"][next(reversed(c.INCUMBENTS))], "anchor_hash", "2" * 64),
        ]:
            with self.subTest(field=field, value=value), patch.dict(row, {field: value}):
                with self.assertRaises(ValueError):
                    self.check()

    def test_invalid_baseline_and_sample_agree(self):
        name = next(iter(c.INCUMBENTS))
        self.plan["baseline"]["validators"][name]["store_held"] = False
        self.sample["incumbents"] = deepcopy(self.plan["baseline"])
        with self.assertRaises(ValueError):
            self.check()

    def test_stdin(self):
        args = ["capacity.py", "--plan-sha256", c.canonical_sha256(self.plan),
                "--since", "100", "--through", "104"]
        for payload, code in [(json.dumps(self.obj), 0), ('{"p":1,"p":1}', 2), ("{}", 2),
                              ("[]", 2), ('{"plan": NaN}', 2), ("bad", 2)]:
            out = io.StringIO()
            with patch("sys.argv", args), patch("sys.stdin", io.StringIO(payload)), patch("sys.stdout", out):
                self.assertEqual(c.main(), code)
            self.assertIs(json.loads(out.getvalue())["deployment_authorized"], False)


if __name__ == "__main__":
    unittest.main()
