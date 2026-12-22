"""Exercise the package selector and compile the bridge's platform guards on macOS."""
import os
from pathlib import Path
import subprocess
import sys
import unittest

ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(sys.platform == "darwin", "requires Xcode")
class SimulatorDebugTests(unittest.TestCase):
    def test_conflicting_inputs(self):
        clean = {k: v for k, v in os.environ.items() if not k.startswith("MOBILE_SDK_")}
        for name in ("MOBILE_SDK_APPLE_ARTIFACT_DIR", "MOBILE_SDK_LOCAL_UNIT_ARTIFACT_DIR",
                     "MOBILE_SDK_APPLE_DEVICE_DEMO_ARTIFACT_DIR"):
            with self.subTest(name=name):
                env = dict(clean, MOBILE_SDK_IOS_SIMULATOR_DEBUG="1")
                env[name] = str(ROOT)
                result = subprocess.run(
                    ["swift", "package", "--package-path", str(ROOT / "IrohaSwift"), "dump-package"],
                    env=env, text=True, capture_output=True, check=False,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("simulator Debug cannot be combined", result.stderr)

    def test_compiler_guards(self):
        source = (ROOT / "IrohaSwift/Sources/IrohaSwift/NativeBridge.swift").read_text()
        guards = source.split("#if IROHASWIFT_DEVICE_DEMO_ARTIFACT", 1)[0]
        for sdk, target, debug, diagnostic in (
            ("iphonesimulator", "arm64-apple-ios18.0-simulator", True, None),
            ("iphonesimulator", "arm64-apple-ios18.0-simulator", False, "cannot enter a Release build"),
            ("iphoneos", "arm64-apple-ios18.0", True, "requires an arm64 iOS Simulator"),
        ):
            with self.subTest(target=target, debug=debug):
                path = subprocess.check_output(["xcrun", "--sdk", sdk, "--show-sdk-path"], text=True).strip()
                cmd = ["xcrun", "swiftc", "-typecheck", "-sdk", path, "-target", target,
                       "-D", "IROHASWIFT_SIMULATOR_ARTIFACT"]
                if debug:
                    cmd.extend(["-D", "IROHASWIFT_SIMULATOR_DEBUG"])
                result = subprocess.run(cmd + ["-"], text=True, input=guards, capture_output=True, check=False)
                if diagnostic:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(diagnostic, result.stderr)
                else:
                    self.assertEqual(result.returncode, 0, result.stderr)
