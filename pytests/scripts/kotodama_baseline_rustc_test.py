"""Cross-revision controls for the frozen Kotodama query compiler."""

import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
sys.path.insert(0, str(SCRIPTS))
import check_kotodama_perf as perf
import kotodama_baseline_rustc as wrapper


def digest(data):
    return hashlib.sha256(data).hexdigest()


class FrozenQueryCompilerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        parent = Path(temp.name).resolve()
        self.root = parent / "checkout"
        self.query = self.root / wrapper.QUERY_SOURCE
        self.query.parent.mkdir(parents=True)
        self.package = self.query.parent.parent
        self.lib = self.package / "src/lib.rs"
        self.lib.parent.mkdir()
        self.lib.write_text("fn main() {}")
        self.query.write_text("fn main() { /* original */ }")
        self.external = parent / "fixture.rs"
        self.external.write_text("fn main() { /* grant */ }")
        lock = self.root / "Cargo.lock"
        lock.write_bytes(b"version = 4\n")
        git = ["git", "-C", str(self.root)]
        subprocess.run([*git, "init", "-q"], check=True)
        subprocess.run([*git, "add", "."], check=True)
        subprocess.run(
            [*git, "-c", "user.name=Kotodama test", "-c", "user.email=test@example.invalid",
             "commit", "-qm", "frozen query fixture"],
            check=True,
        )
        self.rev = perf._git_head(self.root)
        for patch in (
            mock.patch.object(perf, "QUERY_BASELINE_SHA", self.rev),
            mock.patch.object(perf, "QUERY_BASELINE_CARGO_LOCK_SHA256", digest(lock.read_bytes())),
            mock.patch.object(wrapper, "ORIGINAL_QUERY_SHA256", digest(self.query.read_bytes())),
            mock.patch.object(wrapper, "EFFECTIVE_QUERY_SHA256", digest(self.external.read_bytes())),
            mock.patch.dict(os.environ, KOTODAMA_BASELINE_ROOT=str(self.root),
                            CARGO_MANIFEST_DIR=str(self.package),
                            KOTODAMA_BASELINE_QUERY_FIXTURE=str(self.external)),
            mock.patch("subprocess.check_output", return_value="rustc 1.99.1"),
        ):
            patch.start()
            self.addCleanup(patch.stop)
        self.query_args = ["--crate-name", "queries", "--cfg", "test", str(self.query)]
        self.lib_args = ["--crate-name", "iroha_core", "--crate-type", "lib", str(self.lib)]

    def test_only_query_checkout_and_query_lane_accept_fixture_or_dependency_adjustment(self):
        self.assertEqual(wrapper.compiler_args("rustc", self.query_args)[-1], str(self.external))
        self.assertEqual(wrapper.compiler_args("rustc", self.lib_args),
                         [*self.lib_args, wrapper.WARNINGS["iroha_core", "lib"]])
        with mock.patch.object(perf, "QUERY_BASELINE_SHA", perf.BASELINE_SHA):
            for args in (self.query_args, self.lib_args):
                with self.subTest(args=args), self.assertRaisesRegex(perf.GateError, "revision mismatch"):
                    wrapper.compiler_args("rustc", args)
        del os.environ["KOTODAMA_BASELINE_QUERY_FIXTURE"]
        with self.assertRaisesRegex(SystemExit, "requires the authenticated query fixture"):
            wrapper.compiler_args("rustc", self.query_args)
        with self.assertRaisesRegex(SystemExit, "revision mismatch"):
            wrapper.compiler_args("rustc", self.lib_args)

    def test_query_lane_authenticates_lock_and_original_file_before_all_adjustments(self):
        for args in (self.query_args, self.lib_args):
            with (
                self.subTest(args=args),
                mock.patch.object(perf, "QUERY_BASELINE_CARGO_LOCK_SHA256", "0" * 64),
                self.assertRaisesRegex(perf.GateError, "lock digest mismatch"),
            ):
                wrapper.compiler_args("rustc", args)
            with (
                self.subTest(args=args),
                mock.patch.object(wrapper, "ORIGINAL_QUERY_SHA256", "0" * 64),
                self.assertRaisesRegex(SystemExit, "original query fixture mismatch"),
            ):
                wrapper.compiler_args("rustc", args)
        self.lib.write_text("fn main() { /* modified dependency */ }")
        with self.assertRaisesRegex(perf.GateError, "source drift"):
            wrapper.compiler_args("rustc", self.query_args)

    def test_query_dependency_rejects_tampered_input_and_indirect_external_path(self):
        alias = self.external.with_name("alias.rs")
        alias.symlink_to(self.external)
        with (
            mock.patch.dict(os.environ, KOTODAMA_BASELINE_QUERY_FIXTURE=str(alias)),
            self.assertRaisesRegex(SystemExit, "outside the checkout"),
        ):
            wrapper.compiler_args("rustc", self.lib_args)
        self.external.write_bytes(b"changed fixture")
        with self.assertRaisesRegex(SystemExit, "effective query fixture mismatch"):
            wrapper.compiler_args("rustc", self.lib_args)


if __name__ == "__main__":
    unittest.main()
