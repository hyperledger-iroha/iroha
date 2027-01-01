"""The compiled feature list of a Taira release, from genuine Cargo runs.

A tiny workspace declares packages with the names of the two owners of test-only
features. Cargo builds it, so the parsed messages are Cargo's own.
"""

from pathlib import Path
import importlib.util
import json
import shutil
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "taira_release.py"
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location("taira_release_features_tests", SCRIPT)
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)

MANIFESTS = {
    "Cargo.toml": '[workspace]\nresolver = "2"\nmembers = ["core", "model", "node"]\n',
    "core/Cargo.toml": '[package]\nname = "iroha_core"\nversion = "2.0.0"\nedition = "2021"\n'
                       '[features]\niroha-core-tests = []\nzeta = []\nalpha = []\n',
    "model/Cargo.toml": '[package]\nname = "iroha_data_model"\nversion = "2.0.1"\nedition = "2021"\n'
                        '[features]\ntest-fixtures = []\n',
    "node/Cargo.toml": '[package]\nname = "irohad"\nversion = "2.0.0"\nedition = "2021"\n'
                       '[dependencies]\niroha_core = { path = "../core", features = ["zeta", "alpha"] }\n'
                       'iroha_data_model = { path = "../model" }\n'
                       # A development dependency must not count as part of a release.
                       '[dev-dependencies]\niroha_data_model = { path = "../model", features = ["test-fixtures"] }\n'
                       '[features]\nfixtures = ["iroha_core/iroha-core-tests"]\n'
                       'model-fixtures = ["iroha_data_model/test-fixtures"]\n'
                       '[[bin]]\nname = "iroha3d_taira"\npath = "src/main.rs"\n',
}


@unittest.skipUnless(shutil.which("cargo"), "needs Cargo")
class ReleaseFeatureTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temporary.cleanup)
        cls.root = Path(temporary.name).resolve()
        for name, text in MANIFESTS.items():
            path = cls.root / name
            path.parent.mkdir(exist_ok=True)
            path.write_text(text)
        for package in ("core", "model"):
            (cls.root / package / "src").mkdir()
            (cls.root / package / "src/lib.rs").write_text("")
        (cls.root / "node/src").mkdir()
        (cls.root / "node/src/main.rs").write_text("fn main() {}\n")
        cls.executable = cls.root / "target/debug/iroha3d_taira"
        cls.log = cls.build()

    @classmethod
    def build(cls, *features):
        """Build with the release's own message format and return the merged log."""
        log = cls.root / "cargo.log"
        command = ["cargo", "build", "--offline", "--message-format=json-render-diagnostics",
                   "--target-dir", str(cls.root / "target"), "-p", "irohad", "--bin", "iroha3d_taira"]
        if features:
            command += ["--features", ",".join(features)]
        with log.open("wb") as output:
            subprocess.run(command, cwd=cls.root, stdout=output, stderr=subprocess.STDOUT, check=True)
        return log.read_bytes()

    def rows(self, raw):
        log = self.root / "edited.log"
        log.write_bytes(raw)
        return release.compiled_features(log, self.executable)

    def test_the_release_command_asks_cargo_for_its_own_record(self):
        command = release.build_command(Path("/source"), Path("/target"), "cargo", release.TARGET)
        self.assertEqual(command.count("--message-format=json-render-diagnostics"), 1)

    def test_a_clean_build_lists_each_package_with_sorted_features(self):
        expected = ["iroha_core 2.0.0 alpha,zeta", "iroha_data_model 2.0.1 -", "irohad 2.0.0 -"]
        self.assertEqual(self.rows(self.log), expected)
        # A second run compiles nothing and still reports every package.
        self.assertEqual(self.rows(self.build()), expected)

    def test_a_build_with_test_only_features_is_refused(self):
        for selected, named in (("fixtures", "iroha_core/iroha-core-tests"),
                                ("model-fixtures", "iroha_data_model/test-fixtures")):
            with self.subTest(selected), self.assertRaisesRegex(release.PrepareError, named):
                self.rows(self.build(selected))

    def test_a_record_that_may_be_incomplete_is_refused(self):
        lines = self.log.splitlines(keepends=True)
        core = next(line for line in lines if b'"name":"iroha_core"' in line)
        final = next(line for line in lines if b'"build-finished"' in line)
        failed = final.replace(b"true", b"false")
        for name, raw, error in (
                ("owner missing", self.log.replace(core, b""), "no iroha_core"),
                ("cut line", self.log.replace(core, core[:80] + b"\n"), "damaged"),
                ("unfinished", self.log.replace(final, b""), "one successful build"),
                ("failed", self.log.replace(final, failed), "one successful build"),
                ("two runs", self.log + self.log, "one successful build"),
                ("no messages", b"Finished\n", "one successful build")):
            with self.subTest(name), self.assertRaisesRegex(release.PrepareError, error):
                self.rows(raw)
        with self.assertRaisesRegex(release.PrepareError, "one successful build"):
            release.compiled_features(self.root / "cargo.log", self.root / "other/iroha3d_taira")

    def test_registry_and_renamed_packages_keep_their_own_identity(self):
        extra = b"".join(json.dumps({
            "reason": "compiler-artifact", "package_id": identity, "features": features,
            "executable": None}, separators=(",", ":")).encode() + b"\n" for identity, features in (
                ("registry+https://github.com/rust-lang/crates.io-index#sha2@0.11.1", ["std", "alloc"]),
                ("registry+https://github.com/rust-lang/crates.io-index#sha2@0.11.1", ["alloc"]),
                ("git+https://example.test/tool?rev=1#0.3.0", [])))
        rows = self.rows(self.log + extra)
        self.assertEqual([row for row in rows if not row.startswith("iroha")],
                         ["sha2 0.11.1 alloc", "sha2 0.11.1 alloc,std", "tool 0.3.0 -"])


if __name__ == "__main__":
    unittest.main()
