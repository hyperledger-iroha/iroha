"""Offline staging tests using an isolated crate archive and real git apply."""

import hashlib
import io
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import mobile


def crate(members):
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        for name, kind in members:
            member = tarfile.TarInfo(name)
            member.type = kind
            if kind == tarfile.REGTYPE:
                body = b"pub mod proof;\n"
                member.size = len(body)
                archive.addfile(member, io.BytesIO(body))
            else:
                member.linkname = "../outside"
                archive.addfile(member)
    return buffer.getvalue()


class MobileTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name).resolve()
        self.out = self.base / "new stage"
        self.home = self.base / "cargo"
        self.archive = self.home / "registry/cache/local-index" / f"{mobile.PACKAGE}.crate"
        self.archive.parent.mkdir(parents=True)
        self.member = f"{mobile.PACKAGE}/src/fri/mod.rs"
        self.blob = crate([(self.member, tarfile.REGTYPE)])
        self.archive.write_bytes(self.blob)
        digest = hashlib.sha256(self.blob).hexdigest()

        repo = self.base / "test checkout"
        self.exp = repo / "experiments/kagemusha-pq"
        self.exp.mkdir(parents=True)
        (repo / ".git").mkdir()
        self.norito = repo / "crates/norito"
        self.norito.mkdir(parents=True)
        (self.norito / "Cargo.toml").touch()
        (self.exp / "src/nested").mkdir(parents=True)
        (self.exp / "src/nested/wallet.rs").write_text("// Wallet\n")
        for path in ("tests/relays.rs", "examples/settlement.rs"):
            (self.exp / path).parent.mkdir()
            (self.exp / path).write_text("// " + path)
        self.manifest = self.exp / "Cargo.toml"
        self.manifest.write_bytes((mobile.EXPERIMENT / "Cargo.toml").read_bytes())
        self.lock = self.exp / "Cargo.lock"
        original = (mobile.EXPERIMENT / "Cargo.lock").read_text()
        self.lock.write_text(original.replace(mobile.SHA256, digest))
        (self.exp / "mobile").mkdir()
        (self.exp / "src/multiproof").mkdir()
        (self.exp / "src/multiproof/leaf.rs").write_text("use plonky2::field;\n")
        (self.exp / "mobile/leaf.patch").write_text(
            "--- /dev/null\n+++ b/src/leaves.rs\n@@ -0,0 +1 @@\n+// Leaves\n"
        )
        (self.exp / "mobile/striped.rs").write_text("// Striped\n")
        (self.exp / "mobile/stripes_test.rs").write_text("// Stripe equivalence\n")
        (self.exp / "mobile/cache.patch").write_text(
            "--- /dev/null\n+++ b/src/cache.rs\n@@ -0,0 +1 @@\n+// Builder\n"
        )
        (self.exp / "mobile/prover.patch").write_text(
            "--- /dev/null\n+++ b/src/main.rs\n@@ -0,0 +1 @@\n+// Prover\n"
        )
        (self.exp / "mobile/backend.patch").write_text(
            "--- a/src/fri/mod.rs\n+++ b/src/fri/mod.rs\n"
            "@@ -1 +1,2 @@\n pub mod proof;\n+mod striped;\n"
        )
        for mock in (
            patch.object(mobile, "EXPERIMENT", self.exp),
            patch.object(mobile, "SHA256", digest),
            patch.dict(os.environ, CARGO_HOME=str(self.home), GIT_DIR=str(repo / ".git")),
        ):
            mock.start()
            self.addCleanup(mock.stop)

    def test_only_copies_change_and_overlay_applies(self):
        original_manifest = self.manifest.read_text()
        original_lock = self.lock.read_text()
        wallet = mobile.stage(self.out)
        self.assertEqual(wallet, self.out / "wallet")
        self.assertEqual((wallet / "src/main.rs").read_text(), "// Prover\n")
        self.assertEqual((self.out / mobile.PACKAGE / "src/cache.rs").read_text(), "// Builder\n")
        self.assertEqual(self.out.stat().st_mode & 0o077, 0)
        fri = self.out / mobile.PACKAGE / "src/fri"
        self.assertEqual((fri / "mod.rs").read_text(), "pub mod proof;\nmod striped;\n")
        self.assertEqual((fri / "leaf.rs").read_text(), "use crate::field;\n")
        self.assertEqual((wallet / "src/multiproof/leaf.rs").read_text(), "use plonky2::field;\n")
        self.assertEqual((fri.parent / "leaves.rs").read_text(), "// Leaves\n")
        self.assertEqual((fri / "striped.rs").read_text(), "// Striped\n")
        self.assertEqual((wallet / "src/nested/wallet.rs").read_text(), "// Wallet\n")
        self.assertEqual((wallet / "tests/stripes.rs").read_text(), "// Stripe equivalence\n")
        self.assertFalse((self.exp / "tests/stripes.rs").exists())
        for path in ("tests/relays.rs", "examples/settlement.rs"):
            self.assertEqual((wallet / path).read_text(), "// " + path)
            self.assertEqual((self.exp / path).read_text(), "// " + path)
        patched = (wallet / "Cargo.toml").read_text()
        self.assertIn(f'norito = {{ path = "{self.norito}"', patched)
        self.assertIn('[patch.crates-io]\nqp-plonky2 = { path = "../qp-plonky2-1.6.0" }', patched)
        removed = ('source = "registry+https://github.com/rust-lang/crates.io-index"\n'
                   f'checksum = "{mobile.SHA256}"\n')
        self.assertIn(removed, original_lock)
        self.assertEqual((wallet / "Cargo.lock").read_text(), original_lock.replace(removed, ""))
        self.assertEqual(self.manifest.read_text(), original_manifest)
        self.assertEqual(self.lock.read_text(), original_lock)
        self.assertEqual(self.archive.read_bytes(), self.blob)

    def test_path_search_stays_in_a_separate_prover(self):
        (self.exp / "mobile/paths.patch").write_text(
            "--- /dev/null\n+++ b/src/fri/prover.rs\n@@ -0,0 +1 @@\n+use super::paths;\n"
        )
        (self.exp / "mobile/paths.rs").write_text("// Path search\n")
        (self.exp / "mobile/paths_test.rs").write_text("// Check search\n")
        with self.assertRaises(ValueError):
            mobile.stage(self.out, opening_study=True, path_study=True)
        self.assertFalse(self.out.exists())
        clean = mobile.stage(self.base / "ordinary")
        self.assertFalse((clean.parent / mobile.PACKAGE / "src/fri/paths.rs").exists())
        self.assertFalse((clean / "tests/paths.rs").exists())
        study = mobile.stage(self.out, path_study=True)
        fri = study.parent / mobile.PACKAGE / "src/fri"
        self.assertEqual((fri / "prover.rs").read_text(), "use super::paths;\n")
        self.assertEqual((fri / "paths.rs").read_text(), "// Path search\n")
        self.assertEqual((study / "tests/paths.rs").read_text(), "// Check search\n")

    def test_extra_opening_is_explicit_and_excludes_private_test_code(self):
        (self.exp / "mobile/opening.patch").write_text(
            "--- /dev/null\n+++ b/src/plonk/prover.rs\n@@ -0,0 +1 @@\n+mod opening;\n"
        )
        (self.exp / "tests/opening").mkdir()
        sources = ("opening.rs", "opening/product.rs", "opening/public.rs")
        body = "use plonky2::field;\n#[cfg(test)]\nfn private_check() {}\n"
        for name in sources:
            (self.exp / "tests" / name).write_text(body)
        normal = mobile.stage(self.out)
        self.assertFalse((normal.parent / mobile.PACKAGE / "src/plonk/prover.rs").exists())
        special = mobile.stage(self.base / "instrumented", opening_study=True)
        prover = special.parent / mobile.PACKAGE / "src/plonk/prover"
        self.assertEqual(prover.with_suffix(".rs").read_text(), "mod opening;\n")
        for name in sources:
            self.assertEqual((prover / name).read_text(), "use crate::field;\n")
            self.assertEqual((special / "tests" / name).read_text(), body)
        (self.exp / "tests/opening/public.rs").write_text("broken\n")
        bad = self.base / "bad"
        with self.assertRaisesRegex(ValueError, "layout"):
            mobile.stage(bad, opening_study=True)
        self.assertFalse(bad.exists())

    def test_explicit_archive_when_cache_is_missing(self):
        external = self.archive.rename(self.base / self.archive.name)
        with self.assertRaises(ValueError):
            mobile.stage(self.out)
        self.assertTrue(mobile.stage(self.out, external).is_dir())

    def test_direct_overlay_is_explicit_and_exclusive(self):
        for option in ["opening_study", "path_study"]:
            with self.assertRaisesRegex(ValueError, "only one"):
                mobile.stage(self.out, direct_study=True, **{option: True})
        with self.assertRaises(ValueError):
            mobile.stage(self.out, direct_study=True)
        self.assertFalse(self.out.exists())
        for name in ["direct-backend", "direct-wallet"]:
            (self.exp / f"mobile/{name}.patch").write_text(
                "--- /dev/null\n+++ b/src/control.rs\n@@ -0,0 +1 @@\n+// Control\n"
            )
        (self.exp / "mobile/direct").mkdir()
        (self.exp / "mobile/direct/mod.rs").write_text("// Terminal\n")
        (self.exp / "src/recursive").mkdir()
        wallet = mobile.stage(self.out, direct_study=True)
        self.assertEqual((wallet / "src/recursive/direct/mod.rs").read_text(), "// Terminal\n")
        self.assertTrue((wallet / "src/control.rs").is_file())
        self.assertTrue((self.out / mobile.PACKAGE / "src/control.rs").is_file())
        ordinary = mobile.stage(self.base / "ordinary")
        self.assertFalse((ordinary / "src/recursive/direct").exists())
        self.assertFalse((ordinary / "src/control.rs").exists())
        self.assertFalse((ordinary.parent / mobile.PACKAGE / "src/control.rs").exists())

    def test_missing_overlay_test_does_not_create_partial_stage(self):
        (self.exp / "mobile/stripes_test.rs").unlink()
        with self.assertRaisesRegex(ValueError, "stripes_test.rs"):
            mobile.stage(self.out)
        self.assertFalse(self.out.exists())

    def test_refuses_modified_archive_or_lock(self):
        self.archive.write_bytes(self.blob + b"extra")
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            mobile.stage(self.out)
        self.archive.write_bytes(self.blob)
        self.lock.write_text(self.lock.read_text().replace(mobile.SHA256, "0" * 64))
        with self.assertRaisesRegex(ValueError, "lock"):
            mobile.stage(self.out)
        self.assertFalse(self.out.exists())

    def test_protected_and_preexisting_locations_are_untouched(self):
        other = self.base / "worktree"
        other.mkdir()
        (other / ".git").touch()
        link = self.base / "alias"
        link.symlink_to(other)
        for parent in (self.exp, self.home / "registry", other, link):
            with self.subTest(parent=parent), self.assertRaises(ValueError):
                mobile.stage(parent / "unsafe")
            self.assertFalse((parent / "unsafe").exists())
        self.out.mkdir()
        sentinel = self.out / "keep"
        sentinel.write_bytes(b"original")
        with self.assertRaises(FileExistsError):
            mobile.stage(self.out)
        self.assertEqual(sentinel.read_bytes(), b"original")

    def test_rejects_unsafe_tar_members_and_duplicate_destinations(self):
        for index, (name, kind) in enumerate((
            (f"{mobile.PACKAGE}/../outside", tarfile.REGTYPE),
            ("other/src/lib.rs", tarfile.REGTYPE),
            (self.member, tarfile.SYMTYPE), (self.member, tarfile.LNKTYPE),
            (self.member, tarfile.FIFOTYPE),
        )):
            with self.subTest(name=name, kind=kind), self.assertRaises(ValueError):
                mobile.unpack(crate([(name, kind)]), self.base / str(index))
        self.assertFalse((self.base / "outside").exists())
        with self.assertRaises(FileExistsError):
            mobile.unpack(crate([(self.member, tarfile.REGTYPE)] * 2), self.out)

    def test_failed_patch_or_copy_cleans_only_fresh_output(self):
        failure = subprocess.CalledProcessError(1, ["git", "apply"])
        with patch("mobile.subprocess.run", side_effect=failure):
            with self.assertRaises(subprocess.CalledProcessError):
                mobile.stage(self.out)
        self.assertFalse(self.out.exists())
        (self.exp / "src/link").symlink_to(self.lock)
        with self.assertRaises(ValueError):
            mobile.stage(self.out)
        self.assertFalse(self.out.exists())
        self.assertTrue(self.lock.is_file())


if __name__ == "__main__":
    unittest.main()
