"""CPU-only provenance guard tests; no native build, server or network needed."""
import importlib.util
import json
from pathlib import Path
import shutil
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("arena_prepare_cpu", ROOT / "scripts/check_arena_prepare_cpu.py")
CPU = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CPU)


class PreparationProvenanceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.fixtures = self.root / "fixtures"
        self.fixtures.mkdir()
        original = ROOT / "crates/iroha_core_privacy/tests/fixtures"
        for name in ("arena_prepare_reference.json", "arena_prepare_reference.txt", "arena_prepare_maps.txt", "arena_prepare_motion_reference.txt"):
            shutil.copyfile(original / name, self.fixtures / name)
        self.observer = self.root / "observer.rs"
        self.capture = self.root / "capture.py"
        shutil.copyfile(ROOT / "scripts/arena_prepare_observer.rs", self.observer)
        shutil.copyfile(ROOT / "scripts/capture_arena_prepare_reference.py", self.capture)

    def verify(self):
        return CPU.verify_reference(self.fixtures, self.observer, self.capture)

    def metadata(self, change):
        path = self.fixtures / "arena_prepare_reference.json"
        data = json.loads(path.read_text())
        change(data)
        path.write_text(json.dumps(data))

    def test_actual_observations_are_bound(self):
        self.assertEqual(self.verify()["cases"], 142)

    def test_each_source_or_fixture_tamper_rejects(self):
        for path in (self.observer, self.capture, self.fixtures / "arena_prepare_reference.txt", self.fixtures / "arena_prepare_maps.txt", self.fixtures / "arena_prepare_motion_reference.txt"):
            with self.subTest(path=path.name):
                original = path.read_bytes()
                path.write_bytes(original + b"\n")
                with self.assertRaisesRegex(ValueError, "hash mismatch"):
                    self.verify()
                path.write_bytes(original)

    def test_missing_rejection_or_observation_count_rejects(self):
        for key in ("cases", "motion_cases", "supported_cases", "rejected_cases"):
            original = (self.fixtures / "arena_prepare_reference.json").read_bytes()
            with self.subTest(key=key):
                self.metadata(lambda data: data.pop(key))
                with self.assertRaisesRegex(ValueError, "inventory mismatch"):
                    self.verify()
            (self.fixtures / "arena_prepare_reference.json").write_bytes(original)

    def test_nonobject_metadata_rejects(self):
        (self.fixtures / "arena_prepare_reference.json").write_text("[]")
        with self.assertRaisesRegex(ValueError, "unsupported"):
            self.verify()

    def test_exact_actual_field_extraction(self):
        source = (ROOT / "crates/iroha_core_privacy/src/privacy_engines/transparent_stark.rs").read_text()
        body = CPU.field_body(source)
        self.assertIn("impl GoldilocksFieldV1", body)
        self.assertNotIn("pub struct GoldilocksFp4V1", body)
        with self.assertRaises(ValueError):
            CPU.field_body(source.replace("/// Canonical Goldilocks field element.", "changed"))
        with self.assertRaises(ValueError):
            CPU.field_body(source + "\n/// Canonical Goldilocks field element.\n")


if __name__ == "__main__":
    unittest.main()
