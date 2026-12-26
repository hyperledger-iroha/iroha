#!/usr/bin/env python3
"""Focused storage admission tests; no deployment, SSH, or secret inputs."""
from pathlib import Path
import importlib.util
import json
import os
import re
import tempfile
import subprocess
import sys
from unittest import mock
import unittest

PATH = Path(__file__).resolve().parents[1] / 'taira_disk_capacity.py'
SPEC = importlib.util.spec_from_file_location('taira_disk_capacity', PATH)
capacity = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(capacity)


def plan(*rows):
    return {'schema': capacity.PLAN_SCHEMA, 'allocations': list(rows)}


def row(path='/data', size=0, inodes=0):
    return {'path': path, 'label': 'future allocation', 'bytes': size, 'inodes': inodes}


def fs(device=1, size=100, inodes=100):
    return {'device': device, 'anchor': '/data', 'fragment_bytes': 4096,
            'available_bytes': size, 'available_inodes': inodes}


class CapacityTests(unittest.TestCase):
    def test_cohost_paths_aggregate_before_admission(self):
        result = capacity.evaluate(plan(row('/a', 60), row('/b', 60)), inspect=lambda _: fs())
        self.assertFalse(result['passed'])
        self.assertEqual(len(result['filesystems']), 1)
        self.assertEqual(result['filesystems'][0]['required_bytes'], 120)

    def test_separate_devices_are_not_falsely_aggregated(self):
        result = capacity.evaluate(plan(row('/a', 60), row('/b', 60)),
                                   inspect=lambda path: fs(device=1 if str(path) == '/a' else 2))
        self.assertTrue(result['passed'])
        self.assertEqual(len(result['filesystems']), 2)

    def test_byte_room_does_not_hide_inode_exhaustion(self):
        result = capacity.evaluate(plan(row(size=10, inodes=101)), inspect=lambda _: fs())
        self.assertFalse(result['passed'])
        self.assertIn('inodes', result['errors'][0])

    def test_available_space_uses_lowest_observation(self):
        observations = iter([fs(size=100), fs(size=50)])
        result = capacity.evaluate(plan(row('/a', 30), row('/b', 30)), inspect=lambda _: next(observations))
        self.assertFalse(result['passed'])
        self.assertEqual(result['filesystems'][0]['available_bytes'], 50)

    def test_equal_bound_passes_without_reservation(self):
        result = capacity.evaluate(plan(row(size=100, inodes=100)), inspect=lambda _: fs())
        self.assertTrue(result['passed'])
        self.assertFalse(result['reservation_created'])

    def test_invalid_fields_numbers_and_paths_fail(self):
        invalid = [row(size=True), row(inodes=-1), row(size=capacity.MAX_COUNT + 1),
                   row(path='relative'), row(path='/a/../b'), row(path='/a//b'),
                   {**row(), 'secret': 'not accepted'}]
        for item in invalid:
            with self.subTest(item=item), self.assertRaises(capacity.CapacityError):
                capacity.evaluate(plan(item))

    def test_aggregate_overflow_is_not_wrapped(self):
        with self.assertRaises(capacity.CapacityError):
            capacity.evaluate(plan(row(size=capacity.MAX_COUNT), row(size=1)), inspect=lambda _: fs())

    def test_future_directory_uses_actual_parent_filesystem(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            before = set(root.iterdir())
            observed = capacity.inspect_filesystem(root / 'future' / 'store')
            self.assertEqual(observed['device'], root.stat().st_dev)
            self.assertEqual(observed['anchor'], str(root))
            self.assertEqual(set(root.iterdir()), before)

    def test_symlink_component_and_file_anchor_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / 'link').symlink_to(root, target_is_directory=True)
            (root / 'file').write_text('public')
            for path in (root / 'link' / 'new', root / 'file'):
                with self.subTest(path=path), self.assertRaises(capacity.CapacityError):
                    capacity.inspect_filesystem(path)

    def test_actual_statvfs_uses_unprivileged_available(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            expected = os.statvfs(root)
            # Other build/test processes may allocate between live observations.
            # Capture one real statvfs sample and assert the projection of that sample.
            with mock.patch.object(capacity.os, 'fstatvfs', return_value=expected) as observed:
                result = capacity.inspect_filesystem(root)
            observed.assert_called_once()
            self.assertIsInstance(observed.call_args.args[0], int)
            self.assertEqual(result['available_bytes'],
                             expected.f_bavail * (expected.f_frsize or expected.f_bsize))
            self.assertEqual(result['available_inodes'], expected.f_favail)
            self.assertEqual(result['fragment_bytes'], expected.f_frsize or expected.f_bsize)

    def test_allocation_bound_counts_sparse_payload_and_small_file_slack(self):
        self.assertEqual(capacity.allocation_bound(1000, 2, 3, 4096),
                         {'bytes': 1000 + 2 * 4095 + 3 * 4096, 'inodes': 5})
        with self.assertRaises(capacity.CapacityError):
            capacity.allocation_bound(1000, 0, 0, 4096)

    def test_full_fresh_cohost_copy_geometry_and_headroom(self):
        result = capacity.cohost_peak_plan(
            coordinator_path='/journal', upload_path='/srv', service_path='/srv',
            store_paths=['/state/a', '/state/b', '/state/c', '/state/d'],
            runtime_paths=['/runtime/a', '/runtime/b', '/runtime/c', '/runtime/d'],
            artifacts={'bytes': 100, 'inodes': 10}, stage={'bytes': 200, 'inodes': 20},
            per_store={'bytes': 300, 'inodes': 30},
            per_replica_runtime={'bytes': 400, 'inodes': 40}, headroom=[row('/journal', 500, 50)])
        self.assertEqual(sum(r['bytes'] for r in result['allocations']), 3 * 100 + 2 * 200 + 4 * 300 + 4 * 400 + 500)
        self.assertEqual(sum(r['inodes'] for r in result['allocations']), 3 * 10 + 2 * 20 + 4 * 30 + 4 * 40 + 50)
        # Space sufficient for all preseed copies still fails before any writes
        # if it cannot hold the later runtime guest hydration and writable disks.
        observed = capacity.evaluate(result, inspect=lambda _: fs(size=2400, inodes=1000))
        self.assertFalse(observed['passed'])

    def test_runtime_footprint_is_required_and_paths_cannot_alias(self):
        args = dict(coordinator_path='/journal', upload_path='/srv', service_path='/srv',
                    store_paths=['/state/a', '/state/b', '/state/c', '/state/d'],
                    artifacts={'bytes': 1, 'inodes': 1}, stage={'bytes': 1, 'inodes': 1},
                    per_store={'bytes': 1, 'inodes': 1}, headroom=[])
        with self.assertRaises(TypeError):
            capacity.cohost_peak_plan(**args)
        args['per_replica_runtime'] = {'bytes': 1, 'inodes': 1}
        for paths in (['/runtime/a'] * 4, ['/runtime/a'] * 3):
            with self.subTest(paths=paths), self.assertRaisesRegex(capacity.CapacityError, 'runtime paths'):
                capacity.cohost_peak_plan(**args, runtime_paths=paths)

    def test_runtime_allocations_follow_their_actual_filesystem(self):
        result = capacity.cohost_peak_plan(
            coordinator_path='/journal', upload_path='/srv', service_path='/srv',
            store_paths=['/state/a', '/state/b', '/state/c', '/state/d'],
            runtime_paths=['/runtime/a', '/runtime/b', '/runtime/c', '/runtime/d'],
            artifacts={'bytes': 1, 'inodes': 1}, stage={'bytes': 1, 'inodes': 1},
            per_store={'bytes': 1, 'inodes': 1},
            per_replica_runtime={'bytes': 20, 'inodes': 20}, headroom=[])
        observed = capacity.evaluate(result, inspect=lambda path:
                                     fs(device=2, size=100, inodes=79) if str(path).startswith('/runtime/')
                                     else fs(device=1, size=100, inodes=100))
        self.assertFalse(observed['passed'])
        self.assertEqual(len(observed['filesystems']), 2)
        self.assertIn('inodes', observed['errors'][0])

    def test_later_observation_rejects_exhaustion_on_same_host(self):
        allocation = plan(row('/disk', 80))
        self.assertTrue(capacity.evaluate(allocation, inspect=lambda _: fs(size=100))['passed'])
        self.assertFalse(capacity.evaluate(allocation, inspect=lambda _: fs(size=70))['passed'])

    def test_fifo_rejection_is_bounded_without_writer(self):
        with tempfile.TemporaryDirectory() as tmp:
            fifo = Path(tmp) / 'plan.fifo'
            os.mkfifo(fifo)
            result = subprocess.run([sys.executable, str(PATH), '--plan', str(fifo)],
                                    capture_output=True, text=True, timeout=3)
            self.assertEqual(result.returncode, 2)
            self.assertIn('regular file', result.stdout)

    def test_oversized_plan_is_rejected_before_payload_read(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / 'large.json'
            with p.open('wb') as stream:
                stream.truncate(capacity.MAX_PLAN_BYTES + 1)
            with mock.patch.object(capacity.os, 'fdopen', side_effect=AssertionError('must not read')):
                with self.assertRaisesRegex(capacity.CapacityError, '1 MiB'):
                    capacity.read_plan(p)

    def test_reader_rejects_duplicate_fields_and_symlink(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            p = root / 'plan.json'
            p.write_text('{"schema":"a","schema":"b"}')
            with self.assertRaises(capacity.CapacityError):
                capacity.read_plan(p)
            p.write_text(json.dumps(plan(row(str(root)))))
            self.assertEqual(capacity.read_plan(p)['schema'], capacity.PLAN_SCHEMA)
            link = root / 'link.json'
            link.symlink_to(p)
            with self.assertRaises(OSError):
                capacity.read_plan(link)


class CoreDerivationTests(unittest.TestCase):
    def setUp(self):
        self.inputs = {
            "schema": "taira.public-capacity-inputs.v1", "qualification_scope": "core_testnet",
            "secret_contents_read": False, "filesystem": {"fragment_bytes": 4096},
            "artifacts": [
                {"slug": f"taira-validator-{i}", "role": role, "bytes": 128}
                for i in range(1, 5)
                for role in (*capacity.BINARY_ROLES, "config", "genesis", "genesis_hash", "validator_unit")
            ] + [{"slug": "taira-edge", "role": role, "bytes": 128} for role in ("iroha_cli", "edge_config")],
            "stage_files": [], "stage_directories": [], "inventory_inrou_stage_bytes": None,
            "native_sf1_manifest_bindings": None,
        }
        self.build = {"commit": "a" * 40, "source_unchanged": True, "toolchain_unchanged": True,
                      "target": "x86_64-unknown-linux-gnu", "profile": "release", "jobs": 6,
                      "deployed": False, "release_qualified": False,
                      "artifacts": [{"name": name, "size": 101 if name == "iroha" else 103}
                                    for name in capacity.BINARY_ROLES.values()]}
        self.kwargs = dict(expected_commit="a" * 40, coordinator_path="/coordinator", upload_path="/uploads", service_path="/services",
                           store_paths=[], runtime_paths=[], guest_headroom_path="/runtime", edge_service_path="/home/edge/service")

    def derive(self, runtime=None):
        return capacity.derive_capacity(self.inputs, runtime, self.build, **self.kwargs)

    def test_core_derivation_charges_all_native_roles_without_stage_or_runtime(self):
        result = self.derive()
        # Eight validator tools per peer, five CLI, four config bounds, thirteen public artifacts.
        logical = 4 * 8 * 103 + 5 * 101 + 4 * 1024**2 + 13 * 128
        artifact = logical + 54 * 4095 + 64 * 4096
        expected = 3 * artifact + 2 * 1024**3
        self.assertEqual(result["derivation"]["artifact_logical_bytes"], logical)
        self.assertEqual(result["derivation"]["required_bytes"], expected)
        self.assertEqual(len(result["derivation"]["artifact_role_sizes"]), 54)
        self.assertEqual(result["derivation"]["artifacts"]["inodes"], 54 + 64)
        self.assertEqual(len(result["guest_plan"]["allocations"]), 6)
        self.assertNotIn("backing_plan", result)
        self.assertNotIn("backing_required_bytes", result["derivation"])
        self.assertIsNone(result["derivation"]["per_replica_runtime"])
        self.assertFalse(result["derivation"]["reservation_created"])
        self.assertFalse(result["derivation"]["existing_inputs_credited"])
        next(row for row in self.inputs["artifacts"] if row["role"] == "genesis")["bytes"] += 4096
        self.assertEqual(self.derive()["derivation"]["required_bytes"] - expected, 3 * 4096)

    def test_edge_capacity_is_charged_once_on_its_actual_filesystem(self):
        result = self.derive()
        plan = result["guest_plan"]
        edge = capacity.allocation_bound(101 + 128, 2, 8, 4096)
        by_label = {row["label"]: row for row in plan["allocations"]}
        for role in ("artifact uploads", "installed artifacts"):
            self.assertEqual(by_label["edge " + role], {"path": "/home/edge/service",
                                                       "label": "edge " + role, **edge})
            for unit in ("bytes", "inodes"):
                self.assertEqual(by_label["per-role " + role][unit] + edge[unit],
                                 result["derivation"]["artifacts"][unit])
        observed = capacity.evaluate(plan, inspect=lambda path:
            fs(device=2, size=2 * edge["bytes"] - 1, inodes=1000)
            if str(path).startswith("/home/") else fs(device=1, size=1 << 40, inodes=100000))
        self.assertFalse(observed["passed"])
        self.assertEqual(len(observed["filesystems"]), 2)

    def test_rejects_foreign_build_architecture(self):
        self.build["target"] = "aarch64-unknown-linux-gnu"
        with self.assertRaises(capacity.CapacityError):
            self.derive()

    def test_capacity_inventory_tracks_native_required_artifact_roles(self):
        # This join makes native role additions fail here even if a hand-written
        # Python fixture would otherwise continue testing the retired census.
        source = (PATH.parents[1] / "crates/iroha_cli/src/taira_public_reset.rs").read_text()
        def roles(name):
            definition = re.search(rf"const {name}: \[&str; (\d+)\] = \[(.*?)\];", source, re.S)
            self.assertIsNotNone(definition, name)
            values = re.findall(r'"([a-z_0-9]+)"', definition[2])
            self.assertEqual(len(values), int(definition[1]))
            return values
        release = (PATH.parents[1] / "crates/iroha_cli/src/taira.rs").read_text()
        definition = release.split("const RELEASE_BINARIES:", 1)[1].split("];", 1)[0]
        triples = re.findall(r'\(\s*"([a-z_0-9]+)",\s*"([a-z_0-9-]+)",\s*"([a-z_0-9]+)",?\s*\)', definition)
        self.assertEqual([(role, name) for role, name, _ in triples], list(capacity.BINARY_ROLES.items()))
        with mock.patch.object(sys, "path", [str(PATH.parent), *sys.path]):
            from taira_release import BINARIES
        self.assertEqual(tuple((name, package) for _, name, package in triples), BINARIES)
        self.inputs["artifacts"] = [
            {"slug": f"taira-validator-{i}", "role": role, "bytes": 128}
            for i in range(1, 5) for role in (*capacity.BINARY_ROLES, *roles("VALIDATOR_SUPPORT_ROLES"))
        ] + [
            {"slug": "taira-edge", "role": role, "bytes": 128}
            for role in roles("EDGE_ARTIFACT_ROLES")
        ]
        self.assertEqual(len(self.derive()["derivation"]["artifact_role_sizes"]), 54)

    def test_kagami_growth_is_charged_at_every_rollout_copy(self):
        old = self.derive()
        next(row for row in self.build["artifacts"] if row["name"] == "kagami")["size"] += 1024**2
        new = self.derive()
        self.assertEqual(new["derivation"]["required_bytes"] - old["derivation"]["required_bytes"],
                         3 * 4 * 1024**2)
        self.assertNotIn("backing_required_bytes", new["derivation"])

    def test_missing_duplicate_or_foreign_kagami_role_rejected(self):
        original = self.inputs["artifacts"]
        kagami = next(row for row in original if row["role"] == "kagami")
        for variant in ("missing", "retired_inventory", "duplicate", "foreign_role"):
            rows = [dict(row) for row in original]
            if variant == "missing":
                rows.remove(kagami)
            elif variant == "retired_inventory":
                rows = [row for row in rows if row["role"] != "kagami"]
            elif variant == "duplicate":
                rows.append(dict(kagami))
            else:
                next(row for row in rows if row == kagami)["role"] = "unknown_binary"
            self.inputs["artifacts"] = rows
            with self.subTest(variant=variant), self.assertRaisesRegex(capacity.CapacityError, "role inventory"):
                self.derive()

    def test_core_derivation_rejects_every_inrou_dependency_and_missing_unit(self):
        for field, value in (("stage_files", [{"path": "/stage", "bytes": 1}]),
                             ("stage_directories", ["/stage"]), ("inventory_inrou_stage_bytes", 1),
                             ("native_sf1_manifest_bindings", {})):
            original = self.inputs[field]
            self.inputs[field] = value
            with self.subTest(field=field), self.assertRaises(capacity.CapacityError):
                self.derive()
            self.inputs[field] = original
        for field in ("store_paths", "runtime_paths"):
            self.kwargs[field] = ["/unrelated"]
            with self.subTest(field=field), self.assertRaises(capacity.CapacityError):
                self.derive()
            self.kwargs[field] = []
        with self.assertRaises(capacity.CapacityError):
            self.derive({})
        self.inputs["artifacts"] = [row for row in self.inputs["artifacts"] if row["role"] != "validator_unit"]
        with self.assertRaisesRegex(capacity.CapacityError, "role inventory"):
            self.derive()

    def test_explicit_scope_rejects_old_alias_and_incomplete_full_budget(self):
        for scope in (None, "inrou", "full", "full_inrou"):
            self.inputs["qualification_scope"] = scope
            with self.subTest(scope=scope), self.assertRaises(capacity.CapacityError):
                self.derive()


if __name__ == '__main__':
    unittest.main()
