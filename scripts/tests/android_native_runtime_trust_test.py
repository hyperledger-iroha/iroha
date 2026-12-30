"""Public native packages require only the declared build and toolchain inputs."""
import importlib.util
import json
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]


def load_script(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


runner = load_script("run_mobile_hermetic_command")
demo = load_script("mobile_sdk_android_device_demo")


class PublicBridgeBuildTests(unittest.TestCase):
    def test_mobile_profiles_are_issuer_neutral_and_closed(self):
        for profile, inputs in runner.PROFILES.items():
            with self.subTest(profile=profile):
                self.assertFalse(any("WALLET" in key or "ISSUER" in key for key in inputs))
                environment = dict.fromkeys(inputs, "fixture")
                runner.validate_profile_environment(profile, environment)
                for key in ("ISSUER", "ISSUER_KEY", "RUSTFLAGS", "RUSTC_WRAPPER",
                            "CARGO_ENCODED_RUSTFLAGS", "NATIVE_READY"):
                    with self.assertRaisesRegex(RuntimeError, "unexpected"):
                        runner.validate_profile_environment(profile, {**environment, key: "fixture"})

    def test_every_required_build_input_remains_mandatory(self):
        for profile in runner.AUTHENTICATED_CARGO_PROFILES:
            inputs = runner.PROFILES[profile]
            for key in inputs:
                with self.subTest(profile=profile, key=key):
                    with self.assertRaisesRegex(RuntimeError, "missing"):
                        runner.validate_profile_environment(profile, dict.fromkeys(inputs - {key}, "fixture"))

    def test_android_producer_runner_and_device_receipt_agree(self):
        gradle = (ROOT / "kotlin/client-android/build.gradle.kts").read_text()
        inputs = gradle.split("val androidCargoEnvironmentAllowlist = listOf(", 1)[1].split(")", 1)[0]
        expected = sorted(re.findall(r'"([A-Z0-9_]+)"', inputs))
        self.assertEqual(expected, sorted(runner.PROFILES["android-cargo"]))
        self.assertEqual(expected, sorted(runner.PROFILES["android-armv7-diagnostic-cargo"]))
        self.assertEqual(expected, demo.ANDROID_CARGO_INPUTS)
        receipt = gradle.split("fun buildEnvironmentDocument(", 1)[1].split(").apply", 1)[0]
        self.assertIn('"environment_allowlist" to androidCargoEnvironmentAllowlist.sorted()', receipt)
        self.assertEqual(set(re.findall(r'"([a-z0-9_]+)" to ', receipt)), demo.BUILD_ENVIRONMENT_FIELDS)

    def test_apple_handoff_build_and_validator_use_identical_profiles(self):
        handoff = load_script("norito_bridge_apple_slice_handoff")
        validator = load_script("validate_norito_bridge_xcframework")
        builder = (ROOT / "scripts/build_norito_xcframework.sh").read_text()
        # These two JSON objects use only quoted shell substitutions and literals.
        common, published = (
            json.JSONDecoder().raw_decode(block)[0]
            for block in builder.split('"build_environment": ')[1:]
        )
        self.assertEqual(set(common), handoff.BUILD_ENVIRONMENT_KEYS)
        self.assertEqual(set(published), validator.EXPECTED_BUILD_ENVIRONMENT_FIELDS)
        profiles = {
            profile: sorted(runner.PROFILES[profile])
            for profile in handoff.TARGET_PROFILES.values()
        }
        self.assertEqual(published["environment_profiles"], profiles)
        self.assertEqual(validator.EXPECTED_ENVIRONMENT_PROFILES, profiles)

    def test_packagers_and_workflows_do_not_select_wallet_issuers(self):
        for path in (
            "scripts/build_norito_xcframework.sh",
            "scripts/build_norito_local_integration.py",
            "scripts/build_norito_simulator.sh",
            "scripts/norito_simulator_provenance.py",
            "kotlin/client-android/build.gradle.kts",
            ".github/workflows/mobile_sdk_artifacts.yml",
            ".github/workflows/numeric_v1_sdk.yml",
            ".github/workflows/pr_privacy_sdk_guard.yml",
            ".github/workflows/sorafs-orchestrator-sdk.yml",
        ):
            with self.subTest(path=path):
                source = (ROOT / path).read_text()
                self.assertNotIn("MOBILE_SDK_WALLET_", source)
                self.assertNotIn("wallet_runtime_", source)


if __name__ == "__main__":
    unittest.main()
