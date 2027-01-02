"""Synthetic evidence only. Neither the collector nor the host is contacted."""

from copy import deepcopy
import hashlib
import io
import json
import unittest
from unittest.mock import patch

import taira_kusd_capacity as c
import taira_kusd_paired_inputs as p
from .test_capacity import observation


STORAGE = {
    "device": "259:7", "inode": 2, "unrelated_subtrees": 8, "nested": 9,
    "related_mounts_sha256": "3866785b2ed67c30386e8e2d3ab6f64835758bce6658c163488188ca950f8992",
}


def encode(lines):
    return b"".join(json.dumps(row).encode() + b"\n" for row in lines)


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


class Pair(unittest.TestCase):
    def setUp(self):
        self.obj = observation()
        plan, sample = self.obj["plan"], self.obj["sample"]
        self.plan_pin = c.canonical_sha256(plan)
        sample["parent"]["device"] = "259:7"
        sample["filesystems"]["259:7"] = sample["filesystems"].pop("8:1")
        for path, device in sample["targets"].items():
            if device == "8:1":
                sample["targets"][path] = "259:7"
        self.name = next(iter(c.INCUMBENTS))
        heights = dict.fromkeys(c.INCUMBENTS, 21)
        self.lines = [
            {"storage_before": deepcopy(STORAGE)},
            {"initial": heights.copy()},
            dict(schema=p.SCHEMA, host_id=plan["host_id"], plan_sha256=self.plan_pin,
                 start=101, finish=102, progress=True, deployment_authorized=False,
                 initial=dict(validators=deepcopy(plan["baseline"]["validators"]), heights=heights),
                 end=dict(validators=deepcopy(sample["incumbents"]["validators"]),
                          heights=sample["heights"].copy()), storage_after=deepcopy(STORAGE)),
        ]

    def check(self, lines=None, raw=None, pin=None):
        if raw is None:
            raw = encode(self.lines if lines is None else lines)
        return p.evaluate(self.obj, raw, services_sha256=pin or digest(raw),
                          plan_sha256=self.plan_pin, since=100, through=104)

    def test_binding_preserves_capacity_decision(self):
        original = deepcopy(self.obj)
        report = self.check()
        self.assertTrue(report["capacity_and_isolation_ok"])
        self.assertTrue(report["all_validators_advanced"])
        self.assertFalse(report["deployment_authorized"])
        self.assertEqual(report["services_sha256"], digest(encode(self.lines)))
        self.assertEqual(report["observation_sha256"], c.canonical_sha256(original))
        self.assertEqual(self.obj, original)
        self.obj["sample"]["cpu_millicores"]["available"] = 3999
        failed = self.check()
        self.assertFalse(failed["capacity_and_isolation_ok"])
        self.assertFalse(failed["deployment_authorized"])

    def test_both_mount_reads_pinned_even_if_they_agree(self):
        for key, bad in (("device", "8:1"), ("inode", 2.0), ("nested", -1),
                         ("unrelated_subtrees", False), ("related_mounts_sha256", "0" * 64)):
            for before, after in ((True, False), (False, True), (True, True)):
                rows = deepcopy(self.lines)
                if before:
                    rows[0]["storage_before"][key] = bad
                if after:
                    rows[2]["storage_after"][key] = bad
                with self.subTest(key=key, before=before, after=after), self.assertRaises(ValueError):
                    self.check(rows)
        self.obj["sample"] = observation()["sample"]
        with self.assertRaisesRegex(ValueError, "device"):
            self.check()

    def test_separately_reviewed_neighbours(self):
        rows = deepcopy(self.lines)
        rows[0]["storage_before"].update(nested=11, related_mounts_sha256="2" * 64)
        with self.assertRaises(ValueError):
            self.check(lines=rows)
        rows[2]["storage_after"] = deepcopy(rows[0]["storage_before"])
        with self.assertRaises(ValueError):
            self.check(lines=rows, pin=digest(encode(self.lines)))
        self.assertEqual(self.check(lines=rows)["related_mounts_sha256"], "2" * 64)

    def test_stale_unbound_or_malformed(self):
        for key, bad in (("schema", "old"), ("host_id", "5" * 64), ("plan_sha256", "6" * 64),
                         ("deployment_authorized", 0), ("progress", 1), ("start", 100),
                         ("finish", 103), ("finish", 100)):
            rows = deepcopy(self.lines)
            rows[2][key] = bad
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.check(rows)
        with self.assertRaises(ValueError):
            self.check(pin="1" * 64)
        old = deepcopy(self.lines)
        old[0]["storage"] = old[0].pop("storage_before")
        old[2]["storage"] = old[2].pop("storage_after")
        for rows in (old, self.lines[:2], self.lines[::-1], self.lines + [{}]):
            with self.assertRaises(ValueError):
                self.check(rows)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.check(raw=encode(self.lines).replace(b'"inode": 2', b'"inode": 2,"inode": 2', 1))

    def test_each_snapshot_is_bound(self):
        for label in ("initial", "end"):
            rows = deepcopy(self.lines)
            rows[2][label]["validators"][self.name]["storage_inode"] = 777
            with self.assertRaisesRegex(ValueError, "validators"):
                self.check(rows)
            rows = deepcopy(self.lines)
            del rows[2][label]["heights"][self.name]
            with self.assertRaisesRegex(ValueError, "heights"):
                self.check(rows)
        rows = deepcopy(self.lines)
        rows[1]["initial"][self.name] = 20
        with self.assertRaisesRegex(ValueError, "initial height"):
            self.check(rows)
        self.lines[2]["end"]["heights"][self.name] = 23
        with self.assertRaisesRegex(ValueError, "final heights"):
            self.check()

    def test_height_progress_is_separate(self):
        for value in (True, 19, 23):
            rows = deepcopy(self.lines)
            rows[1]["initial"][self.name] = rows[2]["initial"]["heights"][self.name] = value
            with self.assertRaises(ValueError):
                self.check(rows)
        self.lines[1]["initial"][self.name] = self.lines[2]["initial"]["heights"][self.name] = 22
        with self.assertRaisesRegex(ValueError, "progress"):
            self.check()
        self.lines[2]["progress"] = False
        result = self.check()
        self.assertFalse(result["all_validators_advanced"])
        self.assertTrue(result["capacity_and_isolation_ok"])
        self.assertFalse(result["deployment_authorized"])

    def test_cli(self):
        raw = encode(self.lines)
        argv = ["paired_inputs.py", "--services", "synthetic", "--services-sha256", digest(raw),
                "--plan-sha256", self.plan_pin, "--since", "100", "--through", "104"]
        for payload, data, code in [(json.dumps(self.obj), raw, 0), ('{"a":1,"a":1}', raw, 2),
                                    (json.dumps(self.obj), raw + b"\n", 2)]:
            out = io.StringIO()
            with (patch("sys.argv", argv), patch("sys.stdin", io.StringIO(payload)),
                  patch("sys.stdout", out), patch.object(p.Path, "read_bytes", return_value=data)):
                self.assertEqual(p.main(), code)
            report = json.loads(out.getvalue())
            self.assertIs(report["deployment_authorized"], False)
            self.assertEqual(report["capacity_and_isolation_ok"], code == 0)


if __name__ == "__main__":
    unittest.main()
