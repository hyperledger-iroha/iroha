"""Provenance/case guards for source-only carbine observations; no native build."""
import importlib.util
import json
from pathlib import Path
import shutil
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("carbine_cpu", ROOT / "scripts/check_arena_prepare_cpu.py")
CPU = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CPU)


class CarbineProvenanceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.fixtures = self.root / "fixtures"
        self.fixtures.mkdir()
        original = ROOT / "crates/iroha_core_privacy/tests/fixtures"
        for name in ("arena_carbine_reference.json", "arena_carbine_reference.txt", "arena_prepare_maps.txt"):
            shutil.copyfile(original / name, self.fixtures / name)
        self.observer = self.root / "observer.rs"
        self.capture = self.root / "capture.py"
        self.base_capture = self.root / "base_capture.py"
        for source, target in (("arena_prepare_observer.rs", self.observer), ("capture_arena_carbine_reference.py", self.capture), ("capture_arena_prepare_reference.py", self.base_capture)):
            shutil.copyfile(ROOT / "scripts" / source, target)

    def verify(self):
        return CPU.verify_carbine_reference(self.fixtures, self.observer, self.capture, self.base_capture)

    def test_actual_source_corpus_is_bound(self):
        meta = self.verify()
        self.assertEqual(meta["cases"], 52)
        self.assertEqual(meta["supported_cases"], 48)
        self.assertEqual(len(meta["canonical_sources"]), 12)

    def test_each_dependency_or_fixture_tamper_rejects(self):
        for path in (self.observer, self.capture, self.base_capture, self.fixtures / "arena_carbine_reference.txt", self.fixtures / "arena_prepare_maps.txt"):
            with self.subTest(path=path.name):
                original = path.read_bytes()
                path.write_bytes(original + b"\n")
                with self.assertRaisesRegex(ValueError, "hash mismatch"):
                    self.verify()
                path.write_bytes(original)

    def test_counts_rejections_and_duplicate_names_fail_closed(self):
        path = self.fixtures / "arena_carbine_reference.json"
        original = path.read_bytes()
        for key in ("cases", "supported_cases", "rejected_cases"):
            with self.subTest(key=key):
                data = json.loads(original)
                data.pop(key)
                path.write_text(json.dumps(data))
                with self.assertRaisesRegex(ValueError, "inventory mismatch"):
                    self.verify()
        path.write_bytes(original)
        fixture = self.fixtures / "arena_carbine_reference.txt"
        fixture.write_text(fixture.read_text() + fixture.read_text().splitlines()[0] + "\n")
        data = json.loads(original)
        data["fixture_sha256"] = CPU.digest(fixture)
        data["cases"] += 1
        data["supported_cases"] += 1
        path.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "inventory mismatch"):
            self.verify()

    def test_invalid_metadata_fails_closed(self):
        path = self.fixtures / "arena_carbine_reference.json"
        path.write_text("[]")
        with self.assertRaisesRegex(ValueError, "unsupported"):
            self.verify()


class MeleeProvenanceTests(unittest.TestCase):
    def setUp(self):
        CarbineProvenanceTests.setUp(self)
        originals = ROOT / "crates/iroha_core_privacy/tests/fixtures"
        for name in ("arena_melee_reference.json", "arena_melee_reference.txt", "arena_melee_intermediates.txt"):
            shutil.copyfile(originals / name, self.fixtures / name)
        self.melee_capture = self.root / "melee_capture.py"
        self.supplement = self.root / "supplement.rs"
        shutil.copyfile(ROOT / "scripts/capture_arena_melee_reference.py", self.melee_capture)
        shutil.copyfile(ROOT / "scripts/arena_melee_observer.rs", self.supplement)

    def verify(self):
        return CPU.verify_melee_reference(self.fixtures, self.observer, self.supplement, self.melee_capture, self.base_capture)

    def test_original_world_and_phase_corpus_is_bound(self):
        meta = self.verify()
        self.assertEqual((meta["cases"], meta["supported_cases"]), (74, 72))
        self.assertEqual(len(meta["canonical_sources"]), 12)

    def test_each_source_or_observation_tamper_rejects(self):
        for path in (self.observer, self.supplement, self.melee_capture, self.base_capture,
                     self.fixtures / "arena_melee_reference.txt", self.fixtures / "arena_melee_intermediates.txt",
                     self.fixtures / "arena_prepare_maps.txt"):
            with self.subTest(path=path.name):
                original = path.read_bytes()
                path.write_bytes(original + b"\n")
                with self.assertRaisesRegex(ValueError, "hash mismatch"):
                    self.verify()
                path.write_bytes(original)

    def test_phase_omission_duplication_reordering_or_field_loss_refuses(self):
        path = self.fixtures / "arena_melee_intermediates.txt"
        meta_path = self.fixtures / "arena_melee_reference.json"
        original = path.read_text().splitlines()
        meta = json.loads(meta_path.read_text())
        for lines in (original[1:], original + original[:1], original[1:2]+original[:1]+original[2:],
                      [' '.join(original[0].split()[:-1])] + original[1:]):
            path.write_text('\n'.join(lines)+'\n')
            meta["intermediates_sha256"] = CPU.digest(path)
            meta_path.write_text(json.dumps(meta))
            with self.assertRaisesRegex(ValueError, "phase inventory"):
                self.verify()

    def test_unbound_canonical_source_or_invalid_metadata_refuses(self):
        path = self.fixtures / "arena_melee_reference.json"
        meta = json.loads(path.read_text())
        meta["canonical_sources"]["catalog.rs"] = "0" * 64
        path.write_text(json.dumps(meta))
        with self.assertRaisesRegex(ValueError, "canonical source inventory"):
            self.verify()
        path.write_text('[]')
        with self.assertRaisesRegex(ValueError, "unsupported"):
            self.verify()


if __name__ == "__main__":
    unittest.main()
