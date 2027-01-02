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
        self.blob = crate([(self.member, tarfile.REGTYPE),
                           (f"{mobile.PACKAGE}/Cargo.toml", tarfile.REGTYPE)])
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

    def test_tensor_is_a_separately_staged_cyclic_wallet(self):
        for option in ("opening_study", "path_study", "direct_study", "hiding_study"):
            with self.assertRaisesRegex(ValueError, "only one"):
                mobile.stage(self.out, tensor_study=True, **{option: True})
        overlay = self.exp / "mobile/tensor"
        overlay.mkdir()
        for name, target in (("backend", "plonk/mod"), ("wallet", "recursive")):
            (self.exp / f"mobile/tensor-{name}.patch").write_text(
                f"--- /dev/null\n+++ b/src/{target}.rs\n@@ -0,0 +1 @@\n+// Tensor\n"
            )
        for file in ("mod.rs", "circuit.rs", "dot.rs", "dot_test.rs"):
            (overlay / file).write_text(f"// {file}\n")
        with self.assertRaisesRegex(ValueError, "check.rs"):
            mobile.stage(self.out, tensor_study=True)
        self.assertFalse(self.out.exists())
        (overlay / "check.rs").write_text("// check.rs\n")
        moved = overlay.rename(self.base / "moved-tensor")
        overlay.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular tensor"):
            mobile.stage(self.out, tensor_study=True)
        self.assertFalse(self.out.exists())
        overlay.unlink()
        moved.rename(overlay)
        wallet = mobile.stage(self.out, tensor_study=True)
        plonk = self.out / mobile.PACKAGE / "src/plonk"
        for target, file in (
            (wallet / "tests/tensor_dot.rs", "dot_test.rs"),
            (wallet / "src/multiproof/initial/check.rs", "check.rs"),
            (plonk / "dot.rs", "dot.rs"),
            (plonk / "tensor/mod.rs", "mod.rs"),
            (plonk / "tensor/circuit.rs", "circuit.rs"),
        ):
            self.assertEqual(target.read_text(), f"// {file}\n")
        self.assertEqual((wallet / "src/recursive.rs").read_text(), "// Tensor\n")
        ordinary = mobile.stage(self.base / "ordinary")
        self.assertFalse((ordinary.parent / mobile.PACKAGE / "src/plonk/tensor").exists())
        self.assertFalse((ordinary / "tests/tensor_dot.rs").exists())

    def test_monetary_study_isolated_from_the_other_builds(self):
        study = self.exp / "mobile/monetary"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.out, monetary_study=True, power_sizing=True)
        with self.assertRaisesRegex(ValueError, "regular monetary"):
            mobile.stage(self.out, monetary_study=True)
        self.assertFalse(self.out.exists())
        study.mkdir()
        (study / "wallet.patch").write_text(
            "--- /dev/null\n+++ b/src/route.rs\n@@ -0,0 +1 @@\n+// Route\n"
        )
        names = ("kernel.rs", "graph.rs", "reduce.rs", "direct_lattice.rs", "tests.rs")
        for name in ("direct.rs", *names):
            (study / name).write_text(f"// {name}\n")
        (study / "whole.rs").symlink_to(study / "direct.rs")
        with self.assertRaisesRegex(ValueError, "whole.rs"):
            mobile.stage(self.out, monetary_study=True)
        self.assertFalse(self.out.exists())
        (study / "whole.rs").unlink()
        (study / "whole.rs").write_text("// Whole\n")
        src = mobile.stage(self.out, monetary_study=True) / "src"
        self.assertEqual((src / "route.rs").read_text(), "// Route\n")
        self.assertEqual((src / "recursive/whole.rs").read_text(), "// Whole\n")
        self.assertEqual((src / "relation/direct.rs").read_text(), "// direct.rs\n")
        for name in names:
            self.assertEqual((src / "relation/direct" / name).read_text(), f"// {name}\n")
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.base / "meter", monetary_sizing=True, monetary_study=True)
        (study / "sizing.patch").write_text(
            "--- /dev/null\n+++ b/src/measured.rs\n@@ -0,0 +1 @@\n+// Meter\n"
        )
        (study / "measure.rs").write_text("// Pair\n")
        measured = mobile.stage(self.base / "meter", monetary_sizing=True) / "src"
        self.assertTrue((measured / "measured.rs").is_file())
        self.assertEqual((measured / "recursive/whole/measure.rs").read_text(), "// Pair\n")
        self.assertFalse((src / "recursive/whole/measure.rs").exists())
        self.assertFalse((src / "recursive/whole/point.rs").exists())

        point = self.exp / "mobile/point"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.base / "point", point_study=True, point_sizing=True)
        with self.assertRaisesRegex(ValueError, "regular point"):
            mobile.stage(self.base / "point", point_study=True)
        point.mkdir()
        (point / "wallet.patch").write_text(
            "--- /dev/null\n+++ b/src/terminal.rs\n@@ -0,0 +1 @@\n+// Terminal\n"
        )
        (point / "point.rs").write_text("// Point\n")
        (point / "reference.rs").symlink_to(point / "point.rs")
        with self.assertRaisesRegex(ValueError, "reference.rs"):
            mobile.stage(self.base / "point", point_study=True)
        self.assertFalse((self.base / "point").exists())
        (point / "reference.rs").unlink()
        (point / "reference.rs").write_text("// Independent\n")
        isolated = mobile.stage(self.base / "point", point_study=True) / "src"
        self.assertTrue((isolated / "terminal.rs").is_file())
        folder = isolated / "recursive/whole"
        self.assertEqual((folder / "point.rs").read_text(), "// Point\n")
        self.assertEqual((folder / "reference.rs").read_text(), "// Independent\n")
        self.assertFalse((folder / "measure.rs").exists())
        self.assertFalse((folder / "project.rs").exists())
        (point / "sizing.patch").write_text(
            "--- a/src/recursive/whole/measure.rs\n+++ b/src/recursive/whole/measure.rs\n"
            "@@ -1 +1 @@\n-// Pair\n+// Projection\n"
        )
        (point / "project.rs").write_text("// Compiler\n")
        (point / "stride.rs").write_text("// Stride\n")
        meter = mobile.stage(self.base / "both", point_sizing=True) / "src/recursive/whole"
        self.assertEqual((meter / "measure.rs").read_text(), "// Projection\n")
        self.assertTrue((meter / "stride.rs").is_file())
        self.assertEqual((meter / "project.rs").read_text(), "// Compiler\n")
        columns = self.exp / "mobile/columns"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.base / "columns", point_sizing=True, column_study=True)
        with self.assertRaisesRegex(ValueError, "regular column"):
            mobile.stage(self.base / "columns", column_study=True)
        columns.mkdir()
        (columns / "wallet.patch").write_text(
            "--- /dev/null\n+++ b/src/body.rs\n@@ -0,0 +1 @@\n+// Body\n"
        )
        for name in ("column_packet.rs", "reader_suite.rs", "columns.rs", "seven.rs"):
            (columns / name).write_text("// " + name + "\n")
        reader = columns / "reader.rs"
        reader.symlink_to(point / "reference.rs")
        with self.assertRaisesRegex(ValueError, "reader.rs"):
            mobile.stage(self.base / "columns", column_study=True)
        self.assertFalse((self.base / "columns").exists())
        reader.unlink()
        reader.write_text("// Reader\n")
        isolated = mobile.stage(self.base / "columns", column_study=True) / "src"
        self.assertEqual((isolated / "reader.rs").read_text(), "// Reader\n")
        self.assertEqual((isolated / "body.rs").read_text(), "// Body\n")
        self.assertTrue((isolated / "recursive/whole/columns.rs").is_file())
        self.assertFalse((isolated / "recursive/whole/scalar.rs").exists())
        self.assertFalse((isolated / "recursive/whole/measure.rs").exists())
        (columns / "sizing.patch").write_text(
            "--- a/src/recursive/whole/measure.rs\n+++ b/src/recursive/whole/measure.rs\n"
            "@@ -1 +1 @@\n-// Projection\n+// Checked scalar\n"
        )
        (columns / "scalar.rs").write_text("// Scalar\n")
        sized = mobile.stage(self.base / "scalars", column_sizing=True) / "src/recursive/whole"
        self.assertEqual((sized / "measure.rs").read_text(), "// Checked scalar\n")
        self.assertEqual((sized / "scalar.rs").read_text(), "// Scalar\n")
        self.assertTrue((sized / "project.rs").is_file())
        self.assertFalse((meter / "scalar.rs").exists())
        gap = self.exp / "mobile/gap"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.base / "gap", column_study=True, gap_sizing=True)
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.base / "gap", gap_study=True, gap_sizing=True)
        with self.assertRaisesRegex(ValueError, "regular gap"):
            mobile.stage(self.base / "gap", gap_study=True)
        gap.mkdir()
        (gap / "wallet.patch").write_text(
            "--- /dev/null\n+++ b/src/split.rs\n@@ -0,0 +1 @@\n+// Split\n"
        )
        (gap / "gap.rs").write_text("// Identity\n")
        (gap / "reader.rs").symlink_to(reader)
        with self.assertRaisesRegex(ValueError, "reader.rs"):
            mobile.stage(self.base / "gap", gap_study=True)
        self.assertFalse((self.base / "gap").exists())
        (gap / "reader.rs").unlink()
        (gap / "reader.rs").write_text("// Gap reader\n")
        src = mobile.stage(self.base / "gap", gap_study=True) / "src"
        self.assertEqual((src / "split.rs").read_text(), "// Split\n")
        whole = src / "recursive/whole"
        self.assertEqual((whole / "gap.rs").read_text(), "// Identity\n")
        self.assertEqual((whole / "gap/reader.rs").read_text(), "// Gap reader\n")
        self.assertFalse((whole / "measure.rs").exists())
        self.assertFalse((whole / "columns.rs").exists())
        self.assertFalse((whole / "gap/circuit.rs").exists())
        (gap / "sizing.patch").write_text(
            "--- a/src/recursive/whole/measure.rs\n+++ b/src/recursive/whole/measure.rs\n"
            "@@ -1 +1 @@\n-// Projection\n+// Split pair\n"
        )
        (gap / "circuit.rs").write_text("// Both parents\n")
        (gap / "monomial.rs").write_text("// Common factors\n")
        self.assertFalse((whole / "monomial.rs").exists())
        sized = mobile.stage(self.base / "gap-pair", gap_sizing=True) / "src/recursive/whole"
        self.assertEqual((sized / "measure.rs").read_text(), "// Split pair\n")
        self.assertEqual((sized / "gap/circuit.rs").read_text(), "// Both parents\n")
        self.assertEqual((sized / "monomial.rs").read_text(), "// Common factors\n")
        self.assertFalse((sized / "gap/quotient.rs").exists())
        q = self.base / "quotient"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(q, gap_sizing=True, quotient_study=True)
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(q, quotient_study=True, quotient_sizing=True)
        with self.assertRaisesRegex(ValueError, "regular quotient"):
            mobile.stage(q, quotient_study=True)
        quotient = self.exp / "mobile/quotient"
        quotient.mkdir()
        (quotient / "wallet.patch").write_text(
            "--- a/src/recursive/whole/gap.rs\n+++ b/src/recursive/whole/gap.rs\n"
            "@@ -1 +1 @@\n-// Identity\n+// Division\n"
        )
        (quotient / "study.patch").write_text(
            "--- a/src/recursive/whole/gap.rs\n+++ b/src/recursive/whole/gap.rs\n"
            "@@ -1 +1 @@\n-// Division\n+// Private division\n"
        )
        (quotient / "quotient.rs").symlink_to(reader)
        with self.assertRaisesRegex(ValueError, "quotient.rs"):
            mobile.stage(q, quotient_study=True)
        self.assertFalse(q.exists())
        (quotient / "quotient.rs").unlink()
        (quotient / "quotient.rs").write_text("// Private division\n")
        solo = mobile.stage(q, quotient_study=True) / "src/recursive/whole"
        self.assertEqual((solo / "gap.rs").read_text(), "// Private division\n")
        self.assertEqual((solo / "gap/quotient.rs").read_text(), "// Private division\n")
        self.assertFalse((solo / "known.rs").exists())
        self.assertFalse((solo / "gap/circuit.rs").exists())
        (quotient / "sizing.patch").write_text(
            "--- a/src/recursive/whole/gap/circuit.rs\n+++ b/src/recursive/whole/gap/circuit.rs\n"
            "@@ -1 +1 @@\n-// Both parents\n+// Two joint reads\n"
        )
        (quotient / "known.rs").write_text("// Known rows\n")
        (quotient / "boundary.rs").write_text("// Full table\\n")
        self.assertFalse((solo / "gap/boundary.rs").exists())
        pair = self.base / "quotient-pair"
        joint = mobile.stage(pair, quotient_sizing=True) / "src/recursive/whole"
        self.assertEqual((joint / "gap/circuit.rs").read_text(), "// Two joint reads\n")
        self.assertEqual((joint / "gap/quotient.rs").read_text(), "// Private division\n")
        self.assertEqual((joint / "gap/boundary.rs").read_text(), "// Full table\\n")
        self.assertEqual((joint / "known.rs").read_text(), "// Known rows\n")
        new = self.base / "twin"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(new, twin_study=True, twin_sizing=True)
        with self.assertRaisesRegex(ValueError, "regular twin"):
            mobile.stage(new, twin_study=True)
        twin = self.exp / "mobile/twin"
        twin.mkdir()
        (twin / "wallet.patch").write_text(
            "--- a/src/recursive/whole/known.rs\n+++ b/src/recursive/whole/known.rs\n"
            "@@ -1 +1 @@\n-// Known rows\n+// Aligned rows\n"
        )
        (twin / "sizing.patch").write_text(
            "--- a/src/recursive/whole/known.rs\n+++ b/src/recursive/whole/known.rs\n"
            "@@ -1 +1 @@\n-// Aligned rows\n+// Private inputs\n"
        )
        for name in ("alignment", "process", "residue", "successor"):
            (twin / f"{name}.rs").write_text(f"// {name}\n")
        (twin / "public_reader.rs").symlink_to(reader)
        with self.assertRaisesRegex(ValueError, "public_reader.rs"):
            mobile.stage(new, twin_study=True)
        (twin / "public_reader.rs").unlink()
        (twin / "public_reader.rs").write_text("// tensor reader\n")
        wire = mobile.stage(new, twin_study=True) / "src/recursive/whole"
        self.assertEqual((wire / "known.rs").read_text(), "// Aligned rows\n")
        self.assertEqual((wire / "gap/public_reader.rs").read_text(), "// tensor reader\n")
        self.assertEqual((wire / "gap/residue.rs").read_text(), "// residue\n")
        self.assertFalse((wire / "successor.rs").exists())
        deeper = mobile.stage(self.base / "deeper", twin_sizing=True) / "src/recursive/whole"
        self.assertEqual((deeper / "known.rs").read_text(), "// Private inputs\n")
        self.assertEqual((deeper / "successor.rs").read_text(), "// successor\n")
        routed = self.base / "routed"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(routed, twin_sizing=True, route_study=True)
        with self.assertRaisesRegex(ValueError, "regular routing"):
            mobile.stage(routed, route_study=True)
        routing = self.exp / "mobile/route"
        routing.mkdir()
        (routing / "sizing.patch").write_text(
            "--- a/src/recursive/whole/known.rs\n+++ b/src/recursive/whole/known.rs\n"
            "@@ -1 +1 @@\n-// Private inputs\n+// Routing\n")
        for name in ("address", "contract", "route", "layout"):
            (routing / f"{name}.rs").write_text(f"// {name}\n")
        (routing / "routing_wire.rs").symlink_to(reader)
        with self.assertRaisesRegex(ValueError, "routing_wire.rs"):
            mobile.stage(routed, route_study=True)
        (routing / "routing_wire.rs").unlink()
        (routing / "routing_wire.rs").write_text("// routed request\n")
        for name in ("narrow", "rails", "orbit", "verify", "joint", "block_mask", "linear_form", "middle", "image", "inverse", "scalar", "shift", "functional", "span", "single", "tiled", "support", "hiding", "sha_gates", "source"):
            entry = routing / f"{name}.rs"
            entry.symlink_to(reader)
            with self.assertRaisesRegex(ValueError, name):
                mobile.stage(routed, route_study=True)
            entry.unlink()
            entry.write_text(f"// {name}\n")
        actual = mobile.stage(routed, route_study=True) / "src/recursive/whole"
        self.assertEqual((actual / "known.rs").read_text(), "// Routing\n")
        self.assertEqual((actual / "gap/routing_wire.rs").read_text(), "// routed request\n")
        self.assertEqual((actual / "layout.rs").read_text(), "// layout\n")
        for name in ("gap/narrow", "gap/rails", "gap/orbit", "gap/verify", "gap/joint", "gap/block_mask", "gap/linear_form", "gap/middle", "gap/image", "gap/inverse", "gap/scalar", "gap/shift", "gap/functional", "gap/span", "gap/single", "gap/tiled", "support", "hiding", "sha_gates", "source"):
            self.assertEqual((actual / f"{name}.rs").read_text(), f"// {Path(name).name}\n")
            self.assertFalse((deeper / f"{name}.rs").exists())
        self.assertFalse((deeper / "layout.rs").exists())
        self.assertFalse((joint / "process.rs").exists())
        self.assertFalse((sized / "scalar.rs").exists())
        normal = mobile.stage(self.base / "default") / "src"
        for name in ("route.rs", "relation/direct.rs", "recursive/whole.rs"):
            self.assertFalse((normal / name).exists())

    def test_hiding_adds_only_verified_crate_to_an_isolated_tensor_stage(self):
        for option in ("opening_study", "path_study", "direct_study", "tensor_study",
                       "joint_study", "fold_study", "mask_study", "packed_study", "cycle_study",
                       "padded_study", "functional_study", "sealed_study", "affine_study", "setup_study",
                       "rank_two_study", "line_study", "power_study", "power_sizing", "monetary_study",
                       "monetary_sizing", "point_study", "point_sizing", "column_study", "column_sizing",
                       "gap_study", "gap_sizing", "quotient_study", "quotient_sizing",
                       "twin_study", "twin_sizing", "route_study"):
            with self.assertRaisesRegex(ValueError, "only one"):
                mobile.stage(self.out, hiding_study=True, **{option: True})
        tensor = self.exp / "mobile/tensor"
        tensor.mkdir()
        for file in ("mod.rs", "circuit.rs", "dot.rs", "dot_test.rs", "check.rs"):
            (tensor / file).write_text(f"// {file}\n")
        overlay = self.exp / "mobile/hiding"
        (overlay / "src").mkdir(parents=True)
        (overlay / "src/lib.rs").write_text("// Adapter\n")
        (overlay / "hiding.rs").write_text("// Measure\n")
        (overlay / "Cargo.toml.in").write_text("path = @NORITO@\n")
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.out, joint_study=True, fold_study=True)
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.out, mask_study=True, fold_study=True)
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.out, mask_study=True, packed_study=True)
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(self.out, cycle_study=True, packed_study=True)
        cycle = self.exp / "mobile/cycle"
        cycle.mkdir()
        padded = self.exp / "mobile/padded"
        padded.mkdir()
        functional = self.exp / "mobile/functional"
        functional.mkdir()
        (functional / "terminal.rs").write_text("// Transposed\n")
        sealed = self.exp / "mobile/sealed"
        sealed.mkdir()
        power = self.exp / "mobile/power"
        power.mkdir()
        parts = ("tree.rs", "sumcheck.rs", "transcript.rs", "tests.rs",
                 "matrix.rs", "matrix_tests.rs")
        for name in ("power.rs", *parts):
            (power / name).write_text(f"// Power {name}\n")
        line = self.exp / "mobile/line"
        line.mkdir()
        (line / "anchor.rs").write_text("// Full oracle\n")
        (line / "fold.rs").write_text("// Masked fold\n")
        (line / "anchor_tests.rs").write_text("// Full tests\n")
        (line / "line.rs").write_text("// Line reducer\n")
        (line / "tests.rs").write_text("// Line checks\n")
        rank = self.exp / "mobile/rank-two"
        rank.mkdir()
        (rank / "endpoint.rs").write_text("// Shared verifier\n")
        setup = self.exp / "mobile/setup"
        setup.mkdir()
        for name in ("setup.rs", "endpoint.rs", "symbolic.rs"):
            (setup / name).write_text(f"// {name}\n")
        affine = self.exp / "mobile/affine"
        affine.mkdir()
        for name in ("linear.rs", "opening.rs", "control-wallet.rs"):
            (affine / name).write_text(f"// {name}\n")
        (sealed / "pair.rs").write_text("// Parent records\n")
        for name in ("padding.rs", "pad_circuit.rs"):
            (padded / name).write_text(f"// {name}\n")
        packed = self.exp / "mobile/packed"
        packed.mkdir()
        (packed / "top.rs").write_text("// frontier\n")
        files = ("mod", "table", "tree", "fri", "wire", "circuit", "mask_test")
        for name in files:
            (packed / f"{name}.rs").write_text(f"// {name}\n")
        mask = self.exp / "mobile/mask"
        mask.mkdir()
        (mask / "coverage.rs").write_text("// Coverage\n")
        fold = self.exp / "mobile/fold"
        fold.mkdir()
        for name in ("paired", "gate_tests", "rotated", "circuit"):
            (fold / f"{name}.rs").write_text(f"// {name}\n")
        joint = self.exp / "mobile/joint"
        joint.mkdir()
        (self.exp / "src/recursive/compact").mkdir(parents=True)
        (joint / "circuit.rs").write_text("// Parents\n")
        (joint / "hiding.rs").write_text("// Commit\n")
        (joint / "joint.rs").write_text("// Send\n")
        for kind, name in (("tensor-backend", "plonk/mod"), ("tensor-wallet", "recursive"),
                           ("hiding/backend", "backend"), ("hiding/wallet", "wallet"),
                           ("joint/backend", "roots"), ("joint/wallet", "payment"),
                           ("joint/adapter", "reduction"),
                           ("fold/backend", "folded"), ("fold/wallet", "decision"),
                           ("mask/backend", "layout"), ("mask/wallet", "verify_only"),
                           ("packed/backend", "interleaved"), ("packed/wallet", "receive"),
                           ("cycle/wallet", "cyclic"), ("root-pairs", "paths"),
                           ("padded/backend", "projection"), ("padded/wallet", "mask_axis"),
                           ("functional/wallet", "scalar"), ("sealed/wallet", "commitment"),
                           ("affine/wallet", "affine"), ("setup/wallet", "setup"),
                           ("rank-two/wallet", "joint_opening"), ("line/wallet", "power_line"),
                           ("power/wallet", "power_trace"), ("power/sizing", "sizing"),
                           ("hiding/goldilocks", "field")):
            (self.exp / f"mobile/{kind}.patch").write_text(
                f"--- /dev/null\n+++ b/src/{name}.rs\n@@ -0,0 +1 @@\n+// {name}\n"
            )
        gold = self.archive.with_name(f"{mobile.GOLDILOCKS}.crate")
        data = crate([(f"{mobile.GOLDILOCKS}/src/extension.rs", tarfile.REGTYPE)])
        with patch.object(mobile, "GOLDILOCKS_SHA256", hashlib.sha256(data).hexdigest()):
            with self.assertRaisesRegex(ValueError, mobile.GOLDILOCKS):
                mobile.stage(self.out, hiding_study=True)
            self.assertFalse(self.out.exists())
            gold.write_bytes(data + b"extra")
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                mobile.stage(self.out, hiding_study=True)
            self.assertFalse(self.out.exists())
            gold.write_bytes(data)
            moved = overlay.rename(self.base / "moved-hiding")
            overlay.symlink_to(moved, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "regular hiding"):
                mobile.stage(self.out, hiding_study=True)
            self.assertFalse(self.out.exists())
            overlay.unlink()
            moved.rename(overlay)
            wallet = mobile.stage(self.out, hiding_study=True)
            target = self.base / "one opening"
            moved = joint.rename(self.base / "moved-joint")
            joint.symlink_to(moved, target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "regular joint"):
                mobile.stage(target, joint_study=True)
            self.assertFalse(target.exists())
            joint.unlink()
            moved.rename(joint)
            combined = mobile.stage(target, joint_study=True)
        self.assertEqual((combined / "src/recursive/compact/joint.rs").read_text(), "// Send\n")
        self.assertTrue((combined / "src/payment.rs").is_file())
        self.assertTrue((combined / "hiding/src/reduction.rs").is_file())
        self.assertFalse((wallet / "hiding/src/reduction.rs").exists())
        self.assertFalse((combined / "src/wallet.rs").exists())
        joint_backend = target / mobile.PACKAGE / "src"
        self.assertEqual((joint_backend / "plonk/hiding.rs").read_text(), "// Commit\n")
        self.assertTrue((joint_backend / "roots.rs").is_file())
        self.assertEqual((joint_backend / "plonk/tensor/circuit/joint.rs").read_text(), "// Parents\n")
        self.assertTrue((joint_backend / "paths.rs").is_file())
        dst = self.base / "rotated"
        moved = fold.rename(self.base / "moved-fold")
        fold.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular fold"):
            mobile.stage(dst, fold_study=True)
        self.assertFalse(dst.exists())
        fold.unlink()
        moved.rename(fold)
        folded = mobile.stage(dst, fold_study=True)
        self.assertFalse((folded / "hiding").exists())
        self.assertFalse((dst / mobile.GOLDILOCKS).exists())
        self.assertTrue((folded / "src/paired_gate_cases.rs").is_file())
        self.assertTrue((folded / "src/decision.rs").is_file())
        fold_backend = dst / mobile.PACKAGE / "src"
        for name in ("paths", "folded", "plonk/paired", "plonk/tensor/rotated"):
            self.assertTrue((fold_backend / f"{name}.rs").is_file())
        self.assertEqual((fold_backend / "plonk/tensor/circuit/joint.rs").read_text(), "// circuit\n")
        self.assertFalse((folded / "src/recursive/coverage.rs").exists())
        self.assertFalse((fold_backend / "layout.rs").exists())
        pair = self.base / "pair"
        moved = packed.rename(self.base / "moved-packed")
        packed.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular packed"):
            mobile.stage(pair, packed_study=True)
        self.assertFalse(pair.exists())
        packed.unlink()
        moved.rename(packed)
        paired = mobile.stage(pair, packed_study=True)
        for name in files:
            self.assertEqual((paired / f"src/recursive/packed/{name}.rs").read_text(), f"// {name}\n")
        self.assertEqual((paired / "src/recursive/packed/circuit/top.rs").read_text(), "// frontier\n")
        self.assertTrue((paired / "src/receive.rs").is_file())
        self.assertTrue((paired / "src/paired_gate_cases.rs").is_file())
        self.assertTrue((pair / mobile.PACKAGE / "src/interleaved.rs").is_file())
        self.assertFalse((folded / "src/recursive/packed").exists())
        self.assertFalse((paired / "src/recursive/coverage.rs").exists())
        loop = self.base / "loop"
        moved = cycle.rename(self.base / "moved-cycle")
        cycle.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular cycle"):
            mobile.stage(loop, cycle_study=True)
        self.assertFalse(loop.exists())
        cycle.unlink()
        moved.rename(cycle)
        cyclic = mobile.stage(loop, cycle_study=True)
        self.assertEqual((cyclic / "src/cyclic.rs").read_text(), "// cyclic\n")
        self.assertTrue((cyclic / "src/recursive/packed/circuit/top.rs").is_file())
        self.assertFalse((paired / "src/cyclic.rs").exists())
        pad = self.base / "pad"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(pad, cycle_study=True, padded_study=True)
        moved = padded.rename(self.base / "moved-padding")
        padded.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular padded"):
            mobile.stage(pad, padded_study=True)
        self.assertFalse(pad.exists())
        padded.unlink()
        moved.rename(padded)
        result = mobile.stage(pad, padded_study=True)
        self.assertTrue((result / "src/cyclic.rs").is_file())
        self.assertTrue((result / "src/mask_axis.rs").is_file())
        self.assertTrue((pad / mobile.PACKAGE / "src/projection.rs").is_file())
        for name in ("padding.rs", "pad_circuit.rs"):
            rel = "src/recursive/packed/" + name
            self.assertEqual((result / rel).read_text(), f"// {name}\n")
            self.assertFalse((cyclic / rel).exists())
        trial = self.base / "trial"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(trial, padded_study=True, functional_study=True)
        moved = functional.rename(self.base / "moved-functional")
        functional.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular functional"):
            mobile.stage(trial, functional_study=True)
        self.assertFalse(trial.exists())
        functional.unlink()
        moved.rename(functional)
        scalar = mobile.stage(trial, functional_study=True)
        self.assertTrue((scalar / "src/scalar.rs").is_file())
        self.assertTrue((scalar / "src/mask_axis.rs").is_file())
        rel = "src/recursive/packed/terminal.rs"
        self.assertEqual((scalar / rel).read_text(), "// Transposed\n")
        self.assertFalse((result / rel).exists())
        private = self.base / "private"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(private, sealed_study=True, functional_study=True)
        moved = sealed.rename(self.base / "moved-sealed")
        sealed.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular sealed"):
            mobile.stage(private, sealed_study=True)
        self.assertFalse(private.exists())
        sealed.unlink()
        moved.rename(sealed)
        committed = mobile.stage(private, sealed_study=True)
        self.assertTrue((committed / "src/commitment.rs").is_file())
        self.assertTrue((committed / "src/mask_axis.rs").is_file())
        self.assertFalse((committed / rel).exists())
        rel = "src/recursive/packed/pair.rs"
        self.assertEqual((committed / rel).read_text(), "// Parent records\n")
        self.assertFalse((result / rel).exists())
        self.assertFalse((scalar / rel).exists())
        linear = self.base / "linear"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(linear, sealed_study=True, affine_study=True)
        moved = affine.rename(self.base / "moved-affine")
        affine.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular affine"):
            mobile.stage(linear, affine_study=True)
        self.assertFalse(linear.exists())
        affine.unlink()
        moved.rename(affine)
        linear_wallet = mobile.stage(linear, affine_study=True)
        self.assertEqual((linear_wallet / rel).read_text(), "// Parent records\n")
        self.assertTrue((linear_wallet / "src/affine.rs").is_file())
        self.assertTrue((linear_wallet / "src/bin/control-wallet.rs").is_file())
        for name in ("linear.rs", "opening.rs"):
            path = Path("src/recursive/packed") / name
            self.assertEqual((linear_wallet / path).read_text(), f"// {name}\n")
            self.assertFalse((committed / path).exists())
        for name in ("padding.rs", "pad_circuit.rs"):
            self.assertFalse((linear_wallet / "src/recursive/packed" / name).exists())
        accumulated = self.base / "accumulated"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(accumulated, affine_study=True, setup_study=True)
        moved = setup.rename(self.base / "moved-setup")
        setup.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular setup"):
            mobile.stage(accumulated, setup_study=True)
        self.assertFalse(accumulated.exists())
        setup.unlink()
        moved.rename(setup)
        child = mobile.stage(accumulated, setup_study=True)
        for name in ("setup", "affine", "commitment"):
            self.assertTrue((child / f"src/{name}.rs").is_file())
        for name in ("setup.rs", "endpoint.rs", "endpoint/symbolic.rs"):
            path = Path("src/recursive/packed") / name
            self.assertEqual((child / path).read_text(), f"// {path.name}\n")
            self.assertFalse((linear_wallet / path).exists())
        target = self.base / "rank"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(target, setup_study=True, rank_two_study=True)
        moved = rank.rename(self.base / "moved-rank")
        rank.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular rank-two"):
            mobile.stage(target, rank_two_study=True)
        self.assertFalse(target.exists())
        rank.unlink()
        moved.rename(rank)
        joint = mobile.stage(target, rank_two_study=True)
        self.assertTrue((joint / "src/joint_opening.rs").is_file())
        self.assertFalse((child / "src/joint_opening.rs").exists())
        folder = joint / "src/recursive/packed"
        self.assertTrue((folder / "setup.rs").is_file())
        self.assertFalse((folder / "endpoint/symbolic.rs").exists())
        self.assertEqual((folder / "endpoint.rs").read_text(), "// Shared verifier\n")
        fresh = self.base / "power-line"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(fresh, rank_two_study=True, line_study=True)
        moved = line.rename(self.base / "moved-line")
        line.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular line"):
            mobile.stage(fresh, line_study=True)
        self.assertFalse(fresh.exists())
        line.unlink()
        moved.rename(line)
        staged = mobile.stage(fresh, line_study=True)
        sub = staged / "src/recursive/packed"
        self.assertEqual((sub / "line/anchor.rs").read_text(), "// Full oracle\n")
        self.assertEqual((sub / "line/fold.rs").read_text(), "// Masked fold\n")
        self.assertEqual((sub / "line/anchor/tests.rs").read_text(), "// Full tests\n")
        self.assertEqual((sub / "line.rs").read_text(), "// Line reducer\n")
        self.assertEqual((sub / "line/tests.rs").read_text(), "// Line checks\n")
        self.assertTrue((staged / "src/power_line.rs").exists())
        self.assertTrue((staged / "src/joint_opening.rs").exists())
        self.assertFalse((folder / "line.rs").exists())
        self.assertFalse((sub / "line/anchor/power.rs").exists())
        trace = self.base / "power-trace"
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(trace, line_study=True, power_study=True)
        moved = power.rename(self.base / "moved-power")
        power.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular power"):
            mobile.stage(trace, power_study=True)
        self.assertFalse(trace.exists())
        power.unlink()
        moved.rename(power)
        with self.assertRaisesRegex(ValueError, "only one"):
            mobile.stage(trace, power_sizing=True, power_study=True)
        sizing = self.base / "power-sizing"
        sizing_wallet = mobile.stage(sizing, power_sizing=True)
        self.assertTrue((sizing / "src/sizing.rs").is_file())
        self.assertTrue((sizing_wallet / "src/power_trace.rs").is_file())
        self.assertTrue((sizing_wallet / "src/recursive/packed/line/anchor/power/matrix.rs").is_file())
        checked = mobile.stage(trace, power_study=True)
        self.assertFalse((trace / "src/sizing.rs").exists())
        self.assertTrue((checked / "src/power_trace.rs").is_file())
        self.assertTrue((checked / "src/power_line.rs").is_file())
        anchor = checked / "src/recursive/packed/line/anchor"
        self.assertEqual((anchor / "power.rs").read_text(), "// Power power.rs\n")
        for name in parts:
            self.assertEqual((anchor / "power" / name).read_text(), f"// Power {name}\n")
        masked = self.base / "mask"
        moved = mask.rename(self.base / "moved-mask")
        mask.symlink_to(moved, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "regular mask"):
            mobile.stage(masked, mask_study=True)
        self.assertFalse(masked.exists())
        mask.unlink()
        moved.rename(mask)
        diagnostic = mobile.stage(masked, mask_study=True)
        self.assertEqual((diagnostic / "src/recursive/coverage.rs").read_text(), "// Coverage\n")
        self.assertTrue((diagnostic / "src/verify_only.rs").is_file())
        self.assertTrue((diagnostic / "src/decision.rs").is_file())
        self.assertTrue((masked / mobile.PACKAGE / "src/layout.rs").is_file())
        self.assertFalse((masked / mobile.GOLDILOCKS).exists())
        self.assertEqual((self.out / mobile.GOLDILOCKS / "src/field.rs").read_text(), "// field\n")
        self.assertEqual((wallet / "hiding/src/lib.rs").read_text(), "// Adapter\n")
        self.assertIn(str(self.norito), (wallet / "hiding/Cargo.toml").read_text())
        self.assertIn('members = ["hiding"]', (wallet / "Cargo.toml").read_text())
        backend = self.out / mobile.PACKAGE
        self.assertEqual((backend / "src/plonk/hiding.rs").read_text(), "// Measure\n")
        self.assertTrue((backend / "src/plonk/tensor/mod.rs").is_file())
        plain = mobile.stage(self.base / "tensor", tensor_study=True)
        self.assertFalse((plain / "hiding").exists())
        self.assertFalse((plain.parent / mobile.GOLDILOCKS).exists())
        self.assertNotIn("whir-adapter", (plain.parent / mobile.PACKAGE / "Cargo.toml").read_text())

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
