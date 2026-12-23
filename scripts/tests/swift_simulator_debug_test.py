"""Exercise the package selector and compile the bridge's platform guards on macOS."""
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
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

    def test_preflight_rechecks_artifact_before_launch(self):
        """Warm SwiftPM's cache, then change files without touching Package.swift."""
        env = {k: v for k, v in os.environ.items() if not k.startswith("MOBILE_SDK_")}
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp).resolve() / "local checkout"
            subprocess.run(["git", "clone", "-q", "--shared", "--no-checkout", str(ROOT), str(repo)],
                           env=env, check=True)
            for path in ("scripts/with_norito_simulator.sh", "IrohaSwift/Package.swift",
                         "IrohaSwift/Support/NoritoBridge.modulemap"):
                (repo / path).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(ROOT / path, repo / path)
            artifact = repo / "target/norito-simulator/NoritoBridge.xcframework"
            library = artifact / "ios-arm64-simulator"
            headers = library / "Headers"
            include = Path("crates/connect_norito_bridge/include")
            shutil.copytree(ROOT / include, repo / include)
            shutil.copytree(repo / include, headers)
            module = headers / "module.modulemap"
            shutil.copyfile(repo / "IrohaSwift/Support/NoritoBridge.modulemap", module)
            binary = library / "libNoritoBridge.a"
            binary.write_bytes(b"fixture for manifest checks only")
            (artifact / "Info.plist").write_bytes(plistlib.dumps({
                "CFBundlePackageType": "XFWK", "XCFrameworkFormatVersion": "1.0",
                "AvailableLibraries": [dict(LibraryIdentifier=library.name, HeadersPath="Headers",
                                            LibraryPath=binary.name, BinaryPath=binary.name,
                                            SupportedPlatform="ios", SupportedPlatformVariant="simulator",
                                            SupportedArchitectures=["arm64"])],
            }))
            head = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, text=True).strip()
            (artifact / "NoritoBridge.artifacts.json").write_text(json.dumps({
                "native_bridge_abi_version": 34, "artifact_scope": "local-ios-simulator-debug",
                "source_commit": head, "archive_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
            }))
            wrapper = repo / "scripts/with_norito_simulator.sh"
            command = [str(wrapper), "/usr/bin/touch", "command ran"]
            sentinel = Path(tmp) / "command ran"

            def rejected(message):
                result = subprocess.run(command, env=env, cwd=tmp, capture_output=True, text=True)
                self.assertFalse(sentinel.exists(), "consumer ran despite invalid inputs")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)

            sdk = subprocess.check_output(["xcrun", "--sdk", "iphonesimulator", "--show-sdk-path"], text=True)
            subprocess.run(command, env=dict(env, SDKROOT=sdk.strip()), cwd=tmp, check=True)
            sentinel.unlink()
            subprocess.run(["swift", "package", "--package-path", str(repo / "IrohaSwift"), "dump-package"],
                           env=dict(env, MOBILE_SDK_IOS_SIMULATOR_DEBUG="1"), cwd=tmp,
                           stdout=subprocess.DEVNULL, check=True)
            original = binary.read_bytes()
            binary.write_bytes(b"changed")
            rejected("rebuild the matching Debug simulator bridge")
            binary.write_bytes(original)
            module.unlink()
            rejected("missing or mismatched simulator module map")
            module.write_text("module NoritoBridge {}")
            rejected("missing or mismatched simulator module map")
            shutil.copyfile(repo / "IrohaSwift/Support/NoritoBridge.modulemap", module)
            subprocess.run(["git", "update-ref", "HEAD", "HEAD^"], cwd=repo, check=True)
            rejected("rebuild the matching Debug simulator bridge")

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
