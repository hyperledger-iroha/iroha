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
import tomllib
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "taira_release.py"
sys.path.insert(0, str(SCRIPT.parent))
SPEC = importlib.util.spec_from_file_location("taira_release_features_tests", SCRIPT)
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)

MANIFESTS = {
    "Cargo.toml": '[workspace]\nresolver = "2"\nmembers = ["core", "model", "node", "adoption"]\n',
    "core/Cargo.toml": '[package]\nname = "iroha_core"\nversion = "2.0.0"\nedition = "2021"\n'
                       '[features]\niroha-core-tests = []\nzeta = []\nalpha = []\ntaira-cut = []\n',
    "model/Cargo.toml": '[package]\nname = "iroha_data_model"\nversion = "2.0.1"\nedition = "2021"\n'
                        '[features]\ntest-fixtures = []\napplication = []\n',
    "node/Cargo.toml": '[package]\nname = "irohad"\nversion = "2.0.0"\nedition = "2021"\n'
                       '[dependencies]\niroha_core = { path = "../core", features = ["zeta", "alpha"] }\n'
                       'iroha_data_model = { path = "../model" }\n'
                       # A development dependency must not count as part of a release.
                       '[dev-dependencies]\niroha_data_model = { path = "../model", features = ["test-fixtures"] }\n'
                       '[features]\nfixtures = ["iroha_core/iroha-core-tests"]\n'
                       'model-fixtures = ["iroha_data_model/test-fixtures"]\n'
                       '[[bin]]\nname = "iroha3d_taira"\npath = "src/main.rs"\n',
    "adoption/Cargo.toml": '[package]\nname = "iroha_adoption_import"\nversion = "2.0.0"\nedition = "2021"\n'
                           '[dependencies]\niroha_data_model = { path = "../model", features = ["application"] }\n'
                           'iroha_core = { path = "../core", optional = true }\n'
                           '[dev-dependencies]\niroha_data_model = { path = "../model", features = ["test-fixtures"] }\n'
                           '[features]\nseat-sign = []\nmodel-fixtures = ["iroha_data_model/test-fixtures"]\n'
                           'adoption-tools = []\n'
                           'native-successor = ["adoption-tools", "dep:iroha_core"]\n'
                           'cut-run = ["native-successor", "iroha_core/taira-cut"]\n'
                           '[[bin]]\nname = "taira-seat-sign"\npath = "src/main.rs"\nrequired-features = ["seat-sign"]\n'
                           '[[bin]]\nname = "taira-cut-run"\npath = "src/run.rs"\nrequired-features = ["cut-run"]\n'
                           '[[bin]]\nname = "taira-verify-history"\npath = "src/main.rs"\n'
                           'required-features = ["adoption-tools"]\n'
                           '[[bin]]\nname = "taira-cut-transactions"\npath = "src/run.rs"\n'
                           'required-features = ["native-successor"]\n',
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
        for package in ("node", "adoption"):
            (cls.root / package / "src").mkdir()
            (cls.root / package / "src/main.rs").write_text("fn main() {}\n")
        (cls.root / "adoption/src/run.rs").write_text("fn main() {}\n")
        cls.executable = cls.root / "target/debug/iroha3d_taira"
        cls.log = cls.build()

    @classmethod
    def build(cls, *features, select=("-p", "irohad", "--bin", "iroha3d_taira")):
        """Build with the release's own message format and return the merged log."""
        log = cls.root / "cargo.log"
        command = ["cargo", "build", "--offline", "--message-format=json-render-diagnostics",
                   "--target-dir", str(cls.root / "target"), *select]
        if features:
            command += ["--features", ",".join(features)]
        with log.open("wb") as output:
            subprocess.run(command, cwd=cls.root, stdout=output, stderr=subprocess.STDOUT, check=True)
        return log.read_bytes()

    def rows(self, raw):
        log = self.root / "edited.log"
        log.write_bytes(raw)
        return release.compiled_features(log, self.executable)

    def seat_signer(self, *features):
        raw = self.build("seat-sign", *features, select=self.signer_selection)
        log = self.root / "signer.log"
        log.write_bytes(raw)
        return release.compiled_features(log, self.root / "target/debug" / release.SEAT_SIGNER[0],
                                         owners=("iroha_data_model",))

    @property
    def signer_selection(self):
        name, package = release.SEAT_SIGNER
        return ("-p", package, "--bin", name)

    def test_the_seat_signer_is_built_alone_and_does_not_change_the_release(self):
        self.assertEqual(self.seat_signer(), ["iroha_adoption_import 2.0.0 seat-sign",
                                              "iroha_data_model 2.0.1 application"])
        self.assertIn("iroha_data_model 2.0.1 -", self.rows(self.build()))
        # This is why it has its own run: one run gives both programs the same data model.
        together = self.build("iroha_adoption_import/seat-sign",
                              select=("-p", "irohad", "--bin", "iroha3d_taira", *self.signer_selection))
        self.assertIn("iroha_data_model 2.0.1 application", self.rows(together))

    def test_a_seat_signer_with_test_fixtures_or_without_its_model_is_refused(self):
        with self.assertRaisesRegex(release.PrepareError, "iroha_data_model/test-fixtures"):
            self.seat_signer("model-fixtures")
        log = self.root / "signer.log"
        log.write_bytes(b"".join(line for line in log.read_bytes().splitlines(keepends=True)
                                 if b'"name":"iroha_data_model"' not in line))
        with self.assertRaisesRegex(release.PrepareError, "no iroha_data_model"):
            release.compiled_features(log, self.root / "target/debug" / release.SEAT_SIGNER[0],
                                      owners=("iroha_data_model",))

    def test_the_cut_run_is_built_without_the_validator_and_the_validator_never_gets_its_source(self):
        (name, package), *others = release.CUT_RUN, release.VERIFY_HISTORY, release.CUT_TRANSACTIONS
        converter, owner = (program for program, _ in others)
        selection = ("-p", package, "--bin", name)
        log = self.root / "cut-run.log"
        log.write_bytes(self.build("cut-run", select=selection))
        alone = release.compiled_features(log, self.root / "target/debug" / name)
        self.assertEqual(alone, ["iroha_adoption_import 2.0.0 adoption-tools,cut-run,native-successor", "iroha_core 2.0.0 taira-cut",
                                 "iroha_data_model 2.0.1 application"])
        # The other two programs come from the same run. They add no package and no feature to the list.
        log.write_bytes(self.build("cut-run", select=(*selection, "--bin", converter, "--bin", owner)))
        every = [self.root / "target/debug" / program for program in (name, converter, owner)]
        self.assertEqual(release.compiled_features(log, *every), alone)
        # A run that made only one of them does not count as the run of all three.
        for at, program in enumerate((converter, owner), 1):
            log.write_bytes(self.build("cut-run", select=("-p", package, "--bin", program)))
            with self.assertRaisesRegex(release.PrepareError, f"one successful build of {name} and {converter} and {owner}"):
                release.compiled_features(log, *every)
            with self.assertRaisesRegex(release.PrepareError, f"{program} was compiled with iroha_core/taira-cut"):
                release.compiled_features(log, every[at])
        self.assertIn("iroha_core 2.0.0 alpha,zeta", self.rows(self.build()))
        # One run for both programs would give the validator the one-time source.
        together = self.build("iroha_adoption_import/cut-run",
                              select=("-p", "irohad", "--bin", "iroha3d_taira", *selection))
        with self.assertRaisesRegex(release.PrepareError, "iroha3d_taira was compiled with iroha_core/taira-cut"):
            self.rows(together)

    def test_the_seat_signer_is_optional_and_matches_its_manifest(self):
        root = SCRIPT.parents[1]
        manifest = tomllib.loads((root / "crates" / release.SEAT_SIGNER[1] / "Cargo.toml").read_text())
        feature = release.SEAT_SIGNER_FEATURE.removeprefix(release.SEAT_SIGNER[1] + "/")
        self.assertEqual([row["required-features"] for row in manifest["bin"]
                          if row["name"] == release.SEAT_SIGNER[0]], [[feature]])
        self.assertNotIn(release.SEAT_SIGNER, release.BINARIES)
        self.assertEqual([file for _, file, _ in release.feature_lists({})], [release.RESOLVED_FEATURES])
        required = ["prepare", "--expected-commit", "a" * 40, "--expected-signer", "B" * 40, "--zig", "/zig",
                    "--zig-sha256", "c" * 64, "--cargo-zigbuild", "/zigbuild", "--cargo-zigbuild-sha256", "d" * 64,
                    "--output-dir", "/out", "--target-dir", "/target"]
        self.assertFalse(release.parser().parse_args(required).with_seat_signer)
        self.assertTrue(release.parser().parse_args([*required, "--with-seat-signer"]).with_seat_signer)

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
