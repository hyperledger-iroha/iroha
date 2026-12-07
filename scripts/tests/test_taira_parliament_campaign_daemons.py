"""Source and identity controls for the four-validator Parliament campaign."""
import hashlib
import json
import os
import subprocess
from unittest.mock import patch
import tempfile
import unittest
from pathlib import Path

import taira_parliament_campaign_daemons as builder
from taira_parliament_campaign_daemons import PIN_FILE, RELEASE_CHAIN, RELEASE_NETWORK, TEST_CHAIN, inventory, inventory_digest, rebind

ROOT = Path(__file__).resolve().parents[2]


class FixtureIdentityTests(unittest.TestCase):
    def setUp(self):
        self.source = (ROOT / PIN_FILE).read_text()
        self.network = "ab" * 32

    def test_only_two_reviewed_declarations_change(self):
        changed = rebind(self.source, TEST_CHAIN, self.network)
        before = self.source.splitlines(keepends=True)
        after = changed.splitlines(keepends=True)
        self.assertEqual(len(after), len(before))
        start = next(i for i, v in enumerate(before) if "const TAIRA_NETWORK:" in v)
        end = next(i for i, v in enumerate(before) if "const TAIRA_CHAIN:" in v)
        self.assertEqual(before[:start + 1], after[:start + 1])
        self.assertEqual(before[end + 1:], after[end + 1:])
        self.assertEqual("".join(after[start + 1:end]).count("0xab"), 32)
        self.assertEqual(after[end], before[end].replace(RELEASE_CHAIN, TEST_CHAIN))

    def test_reject_foreign_chain_and_non_fixture_genesis(self):
        for chain, network in ((RELEASE_CHAIN, self.network), (TEST_CHAIN, RELEASE_NETWORK),
                               (TEST_CHAIN, "0" * 64), (TEST_CHAIN, "g" * 64)):
            with self.subTest(chain=chain, network=network), self.assertRaises(ValueError):
                rebind(self.source, chain, network)

    def test_refuse_changed_release_pin_or_duplicate_declaration(self):
        for source in (self.source.replace("0x49, 0x78", "0x47, 0x78"),
                       self.source.replace(RELEASE_CHAIN, TEST_CHAIN), self.source + self.source):
            with self.assertRaises(ValueError):
                rebind(source, TEST_CHAIN, self.network)

    def test_manifest_detects_unrelated_source_byte_mode_and_link_change(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            owned = root / "source"
            owned.write_bytes(b"reviewed")
            owned.chmod(0o600)
            (root / "link").symlink_to("source")
            original = inventory(root)
            self.assertEqual(original["source"], [0, hashlib.sha256(b"reviewed").hexdigest()])
            owned.write_bytes(b"foreign")
            self.assertNotEqual(inventory_digest(original), inventory_digest(inventory(root)))
            owned.write_bytes(b"reviewed")
            owned.chmod(0o700)
            self.assertNotEqual(inventory_digest(original), inventory_digest(inventory(root)))
            owned.chmod(0o600)
            (root / "link").unlink()
            (root / "link").symlink_to("missing")
            self.assertNotEqual(inventory_digest(original), inventory_digest(inventory(root)))


class StableSourceTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name).resolve()
        self.cache = self.root / "cache"
        self.repo = self.root / "repo"
        self.commit = "83" * 20
        self.a = self.root / "a.patch"
        self.b = self.root / "b.patch"
        self.a.write_bytes(b"A")
        self.b.write_bytes(b"B")
        self.created = []

        def populate(repo, source, commit, inputs):
            self.assertEqual((repo, commit), (self.repo, self.commit))
            self.created.append(source)
            (source / PIN_FILE).parent.mkdir(parents=True)
            (source / PIN_FILE).write_bytes((ROOT / PIN_FILE).read_bytes())
            (source / "ordinary").write_bytes(b"".join(contents for _, contents in inputs))

        mocked = patch.object(builder, "_populate", side_effect=populate)
        mocked.start()
        self.addCleanup(mocked.stop)

    def lease(self, patches, kind="harness"):
        return builder.stable_source(self.repo, self.cache, self.commit, patches, kind)

    def test_reuse_preserves_mtime_and_separates_kind_and_order(self):
        with self.lease([self.a, self.b]) as source:
            first = source
            old_time = (first / "ordinary").stat().st_mtime_ns
        with self.lease([self.a, self.b]) as source:
            self.assertEqual((source, (source / "ordinary").stat().st_mtime_ns), (first, old_time))
            with self.lease([self.a, self.b], "daemon") as daemon:
                self.assertEqual(daemon.parent, source.parent)
                self.assertNotEqual(daemon, source)
        with self.lease([self.b, self.a]) as source:
            self.assertNotEqual(source.parent, first.parent)
            self.assertEqual((source / "ordinary").read_bytes(), b"BA")
        self.assertEqual(len(self.created), 3)

    def test_reuse_refuses_changed_marker_and_modified_source(self):
        with self.lease([]) as source:
            marker = source.parent / "harness.json"
        original = marker.read_bytes()
        bad = json.loads(original)
        bad["commit"] = "aa" * 20
        marker.write_text(json.dumps(bad))
        with self.assertRaisesRegex(ValueError, "marker mismatch"), self.lease([]):
            self.fail("unexpected lease")
        marker.write_bytes(original)
        (source / "ordinary").write_bytes(b"modified after the run")
        with self.assertRaisesRegex(ValueError, "inventory mismatch"), self.lease([]):
            self.fail("unexpected lease")
        self.assertEqual(len(self.created), 1)

    def test_refuse_source_changes_during_lease(self):
        with self.assertRaisesRegex(ValueError, "inventory mismatch"), self.lease([]) as source:
            (source / "extra").write_bytes(b"x")
        self.assertEqual(len(self.created), 1)

    def test_lease_holds_exclusive_file_lock(self):
        with self.lease([]) as source:
            with (source.parent / "harness.lock").open("rb") as lock:
                with self.assertRaises(BlockingIOError):
                    builder.fcntl.flock(lock.fileno(), builder.fcntl.LOCK_EX | builder.fcntl.LOCK_NB)

    def frozen_reuse(self, kind=None):
        with self.lease([self.a]) as source:
            directory = source.parent
        if kind == "daemon":
            with self.lease([self.a], "daemon"):
                pass
        inputs = self.root / "previous"
        inputs.mkdir()
        item = inputs / "a.patch"
        item.write_bytes(self.a.read_bytes())
        (inputs / "SHA256SUMS").write_text(f"{builder.digest(item)}  a.patch\n")
        return source, patch.dict(os.environ, TAIRA_PARLIAMENT_REUSE_SOURCE=str(directory),
                                  TAIRA_PARLIAMENT_REUSE_INPUTS=str(inputs))

    def test_migrate_verified_source_preserves_unchanged_mtimes_and_records_history(self):
        source, scope = self.frozen_reuse("daemon")
        old = json.loads((source.parent / "harness.json").read_bytes())
        fixed = (source / PIN_FILE).stat()
        ordinary = (source / "ordinary").stat()
        inputs = self.root / "previous"
        original_inputs = inventory(inputs)
        with scope, self.lease([self.b]) as new:
            self.assertEqual(new, source)
            self.assertEqual((new / PIN_FILE).stat().st_mtime_ns, fixed.st_mtime_ns)
            self.assertEqual((new / PIN_FILE).stat().st_ino, fixed.st_ino)
            self.assertGreater((new / "ordinary").stat().st_mtime_ns, ordinary.st_mtime_ns)
            self.assertEqual((new / "ordinary").read_bytes(), b"B")
            recorded = json.loads(next(new.parent.glob("harness-history-*.json")).read_bytes())
            self.assertEqual(recorded["before"], old)
            self.assertEqual(recorded["changed_paths"], ["ordinary"])
            self.assertEqual(recorded["after"]["source_sha256"], inventory_digest(inventory(new)))
            with self.lease([self.b], "daemon") as daemon:
                self.assertEqual(daemon.parent, new.parent)
                self.assertEqual((daemon / "ordinary").read_bytes(), b"B")
                self.assertEqual(len(list(new.parent.glob("daemon-history-*.json"))), 1)
        self.assertEqual(original_inputs, inventory(inputs))
        with self.assertRaisesRegex(ValueError, "marker mismatch"), self.lease([self.a]):
            self.fail("stale source granted")

    def test_materialize_new_daemon_in_corrected_physical_candidate(self):
        source, scope = self.frozen_reuse()
        with scope:
            with self.assertRaisesRegex(ValueError, "select the corrected harness"), self.lease([self.b], "daemon"):
                self.fail("daemon granted before correction")
            with self.lease([self.b]), self.lease([self.b], "daemon") as daemon:
                self.assertEqual(daemon.parent, source.parent)
                self.assertEqual((daemon / "ordinary").read_bytes(), b"B")

    def test_reject_spoiled_previous_manifest_and_foreign_source(self):
        source, scope = self.frozen_reuse()
        old = (source.parent / "harness.json").read_bytes()
        previous = self.root / "previous/a.patch"
        previous.write_bytes(b"forged archive input")
        with scope:
            with self.assertRaisesRegex(ValueError, "frozen input digest mismatch"), self.lease([self.b]):
                self.fail("corrupted frozen manifest accepted")
            previous.write_bytes(b"A")
            (source / "unexpected").write_text("foreign")
            with self.assertRaisesRegex(ValueError, "inventory mismatch"), self.lease([self.b]):
                self.fail("corrupted source accepted")
        self.assertEqual((source.parent / "harness.json").read_bytes(), old)
        self.assertEqual((source / "ordinary").read_bytes(), b"A")
        self.assertFalse((source.parent / "harness-transition.json").exists())

    def test_retry_completes_only_the_interrupted_transition(self):
        source, scope = self.frozen_reuse()
        replace = builder._replace_entry
        def interrupted(*args):
            replace(*args)
            raise InterruptedError("crash after first replacement")
        with scope:
            with patch.object(builder, "_replace_entry", side_effect=interrupted):
                with self.assertRaises(InterruptedError), self.lease([self.b]):
                    self.fail("interrupted migration granted")
            self.assertEqual((source / "ordinary").read_bytes(), b"B")
            self.assertTrue((source.parent / "harness-transition.json").is_file())
            with self.assertRaisesRegex(ValueError, "inventory mismatch|pending migration"), self.lease([self.a]):
                self.fail("different candidate resumed")
            with self.lease([self.b]) as recovered:
                self.assertEqual(recovered, source)
            self.assertFalse((source.parent / "harness-transition.json").exists())
            self.assertEqual(len(list(source.parent.glob("harness-history-*.json"))), 1)

    def test_refuse_unselected_parent_and_different_base(self):
        source, scope = self.frozen_reuse()
        with scope:
            with self.assertRaisesRegex(ValueError, "directly inside"), builder.stable_source(
                    self.repo, self.cache, "76" * 20, [self.b], "harness"):
                self.fail("foreign base selected")
            link = self.cache / (self.commit[:12] + "-" + "f" * 12)
            link.symlink_to(source.parent)
            with patch.dict(os.environ, TAIRA_PARLIAMENT_REUSE_SOURCE=str(link)):
                with self.assertRaisesRegex(ValueError, "directly inside"), self.lease([self.b]):
                    self.fail("symlinked cache source selected")

    def exercise_build(self, fresh=True, fail_fixture=False):
        target = self.root / "target"
        (target / "release").mkdir(parents=True, exist_ok=True)
        output = self.root / ("out-" + str(len(list(self.root.glob("out-*")))))
        built = []
        network = "ba" * 32
        def cargo(argv, *, cwd, env, stdout, **kwargs):
            self.assertIn("--release", argv)
            self.assertEqual(env["CARGO_INCREMENTAL"], "0")
            pins = cwd / PIN_FILE
            built.append((pins.read_bytes(), pins.stat().st_mtime_ns, cwd))
            if fail_fixture and len(built) == 2:
                raise subprocess.CalledProcessError(1, argv)
            (target / "release/iroha3d").write_bytes(b"mock image " + built[-1][0])
            msg = {"reason":"compiler-artifact", "fresh": not fresh, "target":{"name":"iroha_core"},
                   "manifest_path":str(cwd / "crates/iroha_core/Cargo.toml")}
            stdout.write((json.dumps(msg) + "\n").encode())
        with patch.dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_BUILD_JOBS="6",
                        TAIRA_PARLIAMENT_SOURCE_CACHE=str(self.cache)), patch.object(builder.subprocess, "run", side_effect=cargo):
            builder.build(self.repo, output, self.commit, TEST_CHAIN, network, [])
        return output, built

    def test_release_always_recompiled_and_ordinary_pins_restored(self):
        out, first = self.exercise_build()
        other, second = self.exercise_build()
        self.assertEqual(len(self.created), 1)
        self.assertEqual(first[0][2], second[1][2])
        self.assertLess(first[0][1], first[1][1])
        self.assertLess(first[1][1], second[0][1])
        self.assertLess(second[0][1], second[1][1])
        self.assertEqual(first[0][0], (ROOT / PIN_FILE).read_bytes())
        self.assertNotEqual(first[0][0], first[1][0])
        self.assertEqual((first[0][2] / PIN_FILE).read_bytes(), first[0][0])
        for root in (out, other):
            manifest = json.loads((root / "source-manifest.json").read_bytes())
            self.assertTrue(manifest["release_iroha_core_recompiled"])
            self.assertTrue(manifest["fixture_iroha_core_recompiled"])
            self.assertNotEqual(manifest["release_sha256"], manifest["fixture_sha256"])

    def test_stale_core_and_failed_fixture_build_are_refused(self):
        with self.assertRaisesRegex(ValueError, "newly compiled iroha_core"):
            self.exercise_build(fresh=False)
        with self.assertRaises(subprocess.CalledProcessError):
            self.exercise_build(fail_fixture=True)
        with self.lease([], "daemon") as source:
            self.assertEqual((source / PIN_FILE).read_bytes(), (ROOT / PIN_FILE).read_bytes())
        self.assertEqual(len(self.created), 1)


if __name__ == "__main__":
    unittest.main()
