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
        self.manifest = self.exp / "Cargo.toml"
        self.manifest.write_bytes((mobile.EXPERIMENT / "Cargo.toml").read_bytes())
        self.lock = self.exp / "Cargo.lock"
        original = (mobile.EXPERIMENT / "Cargo.lock").read_text()
        self.lock.write_text(original.replace(mobile.SHA256, digest))
        (self.exp / "mobile").mkdir()
        (self.exp / "mobile/striped.rs").write_text("// Striped\n")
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
        self.assertEqual(self.out.stat().st_mode & 0o077, 0)
        fri = self.out / mobile.PACKAGE / "src/fri"
        self.assertEqual((fri / "mod.rs").read_text(), "pub mod proof;\nmod striped;\n")
        self.assertEqual((fri / "striped.rs").read_text(), "// Striped\n")
        self.assertEqual((wallet / "src/nested/wallet.rs").read_text(), "// Wallet\n")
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

    def test_explicit_archive_when_cache_is_missing(self):
        external = self.archive.rename(self.base / self.archive.name)
        with self.assertRaises(ValueError):
            mobile.stage(self.out)
        self.assertTrue(mobile.stage(self.out, external).is_dir())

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
