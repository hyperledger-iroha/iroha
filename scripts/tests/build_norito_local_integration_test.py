"""Exercise local build setup without substituting or building a bridge."""
import contextlib
import io
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import build_norito_local_integration as launcher


class LocalAppleBuildTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        subprocess.run(["/usr/bin/git", "init", "-q", str(self.root)], check=True)
        (self.root / ".gitignore").write_text("target/\n")
        (self.root / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.99.1"\n')
        self.rustup = self.root / "rustup"
        self.rustup.touch(mode=0o700)
        self.rustc = self.root / "rustc"
        self.rustc.touch(mode=0o700)
        self.rustdoc = self.root / "rustdoc"
        self.rustdoc.touch(mode=0o700)
        self.environment = {
            "MOBILE_SDK_RUSTUP_BINARY": str(self.rustup),
            "MOBILE_SDK_WALLET_RUNTIME_AUTHORITY": "application-release-v1",
            "MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX": "3" * 64,
        }

    def test_help_needs_no_build_inputs(self):
        with contextlib.redirect_stdout(io.StringIO()) as output:
            with self.assertRaises(SystemExit) as exit_code:
                launcher.main(["--help"])
        self.assertEqual(exit_code.exception.code, 0)
        self.assertIn("--allow-dirty-source", output.getvalue())

    def test_wrong_python_version_does_not_prepare_build(self):
        with (
            mock.patch.object(launcher.sys, "version_info", (3, 13)),
            mock.patch.object(launcher, "build_invocation") as build_invocation,
            contextlib.redirect_stderr(io.StringIO()) as output,
        ):
            self.assertEqual(launcher.main([]), 1)
        build_invocation.assert_not_called()
        self.assertIn("Python 3.12", output.getvalue())

    def test_missing_trust_input_does_not_create_directories(self):
        del self.environment["MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX"]
        with self.assertRaisesRegex(ValueError, "MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX"):
            launcher.build_invocation(self.root, self.environment, False)
        self.assertFalse((self.root / "target").exists())

    def test_release_selectors_are_refused_before_preparing_lane(self):
        for name, value in (
            ("MOBILE_SDK_REQUIRE_EXTERNAL_APPLE_ARTIFACT", "1"),
            ("IROHA_PRIVACY_RELEASE_CARGO_LOCKFILE_PATH", "/release/Cargo.lock"),
            ("RUSTC_BOOTSTRAP", ""),
        ):
            with self.subTest(name=name):
                with self.assertRaisesRegex(ValueError, "release-only selectors"):
                    launcher.build_invocation(self.root, dict(self.environment, **{name: value}), False)
        self.assertFalse((self.root / "target").exists())

    def test_prepare_preserves_existing_lane(self):
        paths = launcher.prepare_lane(self.root)
        cargo = Path(paths["CARGO_TARGET_DIR"])
        retained = cargo / "existing-build-output"
        retained.write_text("fixture")
        self.assertEqual(launcher.prepare_lane(self.root), paths)
        self.assertEqual(retained.read_text(), "fixture")
        for path in paths.values():
            self.assertEqual(stat.S_IMODE(Path(path).stat().st_mode), 0o700)

    def test_unignored_lane_is_refused_before_creating_directories(self):
        (self.root / ".gitignore").unlink()
        with self.assertRaisesRegex(ValueError, "lane must be ignored"):
            launcher.prepare_lane(self.root)
        self.assertFalse((self.root / "target").exists())

    def test_refuses_aliased_target_before_creating_lane(self):
        outside = self.root / "other"
        outside.mkdir()
        (self.root / "target").symlink_to(outside, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "owned and canonical"):
            launcher.prepare_lane(self.root)
        self.assertEqual(list(outside.iterdir()), [])

    def test_refuses_insecure_existing_directory_without_chmod(self):
        launcher.prepare_lane(self.root)
        cargo = self.root / launcher.LANE / "cargo"
        cargo.chmod(0o755)
        with self.assertRaisesRegex(ValueError, "mode 0700"):
            launcher.prepare_lane(self.root)
        self.assertEqual(stat.S_IMODE(cargo.stat().st_mode), 0o755)

    def test_invokes_existing_builder_with_pinned_toolchain_and_scope(self):
        with mock.patch.object(launcher.subprocess, "check_output",
                               side_effect=[f"{self.rustc}\n", f"{self.rustdoc}\n"]) as rustup:
            command, environment = launcher.build_invocation(self.root, self.environment, True)
        self.assertEqual([call.args[0][1:] for call in rustup.call_args_list], [
            ["which", "--toolchain", "1.99.1", "rustc"],
            ["which", "--toolchain", "1.99.1", "rustdoc"],
        ])
        self.assertEqual(command, [
            "/bin/bash", str(self.root / "scripts/build_norito_xcframework.sh"),
            "--lockfile-path", str(self.root / "Cargo.lock"),
            "--local-integration", "--allow-dirty-source",
        ])
        self.assertEqual(environment["RUSTC"], str(self.rustc))
        self.assertEqual(environment["RUSTDOC"], str(self.rustdoc))
        self.assertEqual(environment["MOBILE_SDK_PYTHON_BINARY"],
                         str(Path(sys.executable).resolve(strict=True)))
        self.assertEqual(environment["CARGO_BUILD_JOBS"], "1")
        self.assertEqual(environment["CARGO_INCREMENTAL"], "0")
        self.assertEqual(environment["CARGO_NET_OFFLINE"], "true")
        for key, value in self.environment.items():
            self.assertEqual(environment[key], value)
        with mock.patch.object(launcher.subprocess, "check_output",
                               side_effect=[str(self.rustc), str(self.rustdoc)]):
            explicit_python = str(self.root / "python3.12")
            clean_command, clean_environment = launcher.build_invocation(
                self.root, dict(self.environment, MOBILE_SDK_PYTHON_BINARY=explicit_python), False,
            )
        self.assertNotIn("--allow-dirty-source", clean_command)
        self.assertEqual(clean_environment["MOBILE_SDK_PYTHON_BINARY"], explicit_python)

    def test_propagates_builder_failure_exit_status(self):
        with (
            mock.patch.object(launcher.sys, "version_info", (3, 12)),
            mock.patch.object(launcher, "build_invocation", return_value=(["builder"], {})),
            mock.patch.object(launcher.subprocess, "run", return_value=subprocess.CompletedProcess([], 17)),
        ):
            self.assertEqual(launcher.main([]), 17)


if __name__ == "__main__":
    unittest.main()
