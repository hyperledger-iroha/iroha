"""Verify the public and archived parts of the frozen source captures offline."""

import hashlib
from pathlib import Path, PurePosixPath
import unittest


ROOT = Path(__file__).resolve().parents[2]
VALIDATION = Path("docs/validation")
B6 = VALIDATION / "parliament_ballot_b6"
ARCHIVE = VALIDATION / "parliament_ballot_archived_sources.sha256"


def inventory(path):
    """Read one repository-relative checksum inventory without accepting duplicate paths."""
    entries = {}
    for line in (ROOT / path).read_text(encoding="utf-8").splitlines():
        digest, name = line.split("  ", 1)
        key = PurePosixPath(name)
        if key.is_absolute() or ".." in key.parts or key in entries:
            raise ValueError(f"{path} contains an invalid or duplicate path {name}")
        entries[key] = digest
    return entries


class PublicCaptureTests(unittest.TestCase):
    def test_frozen_inputs_are_accounted_for(self):
        frozen = inventory(B6 / "B6_ARTIFACTS_SHA256SUMS")
        archived = inventory(ARCHIVE)
        self.assertEqual(len(archived), 71)
        for path, digest in archived.items():
            self.assertEqual(path.suffix, ".template")
            self.assertEqual(frozen[path], digest, path)
            self.assertFalse((ROOT / path).exists(), path)
        bundles = {PurePosixPath(*path.parts[:3]) for path in archived}
        self.assertIn(PurePosixPath(B6), bundles)
        self.assertEqual(len(bundles), 8)
        for bundle in sorted(bundles - {PurePosixPath(B6)}):
            with self.subTest(bundle=bundle):
                manifest = bundle / "SHA256SUMS"
                kept = inventory(manifest)
                removed = {p: h for p, h in archived.items() if p.is_relative_to(bundle)}
                self.assertTrue(kept.keys().isdisjoint(removed))
                for path, digest in kept.items():
                    self.assertTrue(path.is_relative_to(bundle), path)
                    data = (ROOT / path).read_bytes()
                    self.assertEqual(hashlib.sha256(data).hexdigest(), digest, path)
                # The capture writer ordered paths by component, not by raw bytes.
                original = "".join(
                    f"{digest}  {path}\n" for path, digest in sorted((kept | removed).items())
                )
                self.assertEqual(hashlib.sha256(original.encode()).hexdigest(), frozen[manifest])


if __name__ == "__main__":
    unittest.main()
