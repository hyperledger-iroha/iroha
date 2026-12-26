"""Exercise the simulator bridge's provenance, package selector and platform guards."""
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
PROVENANCE = "scripts/norito_simulator_provenance.py"
COMMON = "scripts/norito_simulator_common.sh"
BUILDER = "scripts/build_norito_simulator.sh"
WRAPPER = "scripts/with_norito_simulator.sh"
MODULE_MAP = "crates/connect_norito_bridge/module.modulemap.template"
WALLET = {
    "MOBILE_SDK_WALLET_RUNTIME_AUTHORITY": "application-release-v1",
    "MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX": "1" * 64,
}
# Fixture commits must not read the developer's identity or signing key.
FIXTURE_GIT = {
    "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_AUTHOR_NAME": "fixture", "GIT_AUTHOR_EMAIL": "fixture@example.invalid",
    "GIT_COMMITTER_NAME": "fixture", "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
}


def clean_environment():
    """Drop the caller's bridge selectors."""
    return {k: v for k, v in os.environ.items() if not k.startswith("MOBILE_SDK_")}


def commit(repo, env):
    """Commit everything in a throwaway fixture repository."""
    env = dict(env, **FIXTURE_GIT)
    for command in (["init", "-q"], ["add", "."], ["commit", "-q", "--allow-empty", "-m", "fixture"]):
        subprocess.run(["git", *command], cwd=repo, env=env, check=True)
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=repo, env=env, text=True).strip()


def write_dep_info(repo, path, names):
    """Write the Make rule Cargo emits, with its escaping of spaces."""
    escaped = [str(repo / name).replace(" ", "\\ ") for name in ("lib.a", *names)]
    path.write_text(f"{escaped[0]}: {' '.join(escaped[1:])}\n")


def record_command(repo, framework, dep_info, commit, started_ns):
    """Describe a fixture framework as the build script does."""
    return [sys.executable, "-I", "-B", str(repo / PROVENANCE), "record", "--framework", str(framework),
            "--dep-info", str(dep_info), "--source-commit", commit, "--started-ns", str(started_ns)]


class ProvenanceTests(unittest.TestCase):
    """Check the recorded inputs in a small checkout; no Xcode or Cargo is needed."""

    FILES = {
        ".gitignore": "target/\n", "Cargo.toml": "[workspace]\n", "Cargo.lock": "version = 4\n",
        "crates/bridge/Cargo.toml": "[package]\n", "crates/bridge/src/lib.rs": "pub fn native() {}\n",
        "crates/bridge/tests/native.rs": "#[test] fn native() {}\n", "certs/root.der": "root",
        "vendor/nearby/Package.swift": "// SwiftPM\n",
        "vendor/patched/src/lib.rs": "pub fn patched() {}\n", "IrohaSwift/Sources/Client.swift": "// Swift\n",
    }

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = Path(directory.name).resolve() / "local checkout"
        for name, text in self.FILES.items():
            self.write(name, text)
        self.write(PROVENANCE, (ROOT / PROVENANCE).read_text())
        self.framework = self.repo / "target/norito-simulator/NoritoBridge.xcframework"
        library = "target/norito-simulator/NoritoBridge.xcframework/ios-arm64-simulator"
        self.write(f"{library}/libNoritoBridge.a", "archive")
        self.write(f"{library}/Headers/connect_norito_bridge.h", "#define CONNECT_NORITO_BRIDGE_ABI_VERSION 34\n")
        self.write("target/generated.rs", "// build output")
        self.dep_info = self.repo / "target/lib.d"
        write_dep_info(self.repo, self.dep_info, (
            "crates/bridge/src/lib.rs", "crates/bridge/src/../../../certs/root.der", "target/generated.rs"))
        self.env = dict(clean_environment(), **WALLET)
        commit(self.repo, self.env)
        # Any later timestamp stands for a build that started after these writes.
        self.after_sources = (self.repo / PROVENANCE).stat().st_ctime_ns + 3600 * 10**9

    def write(self, name, text):
        path = self.repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def record(self, started_ns=None):
        started_ns = self.after_sources if started_ns is None else started_ns
        return subprocess.run(
            record_command(self.repo, self.framework, self.dep_info, "c" * 40, started_ns),
            env=self.env, text=True, capture_output=True, check=False)

    def manifest(self):
        result = self.record()
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads((self.framework / "NoritoBridge.artifacts.json").read_text())

    def verify(self, **environment):
        env = {k: v for k, v in dict(self.env, **environment).items() if v is not None}
        return subprocess.run([sys.executable, "-I", "-B", str(self.repo / PROVENANCE), "verify"],
                              env=env, text=True, capture_output=True, check=False)

    def assert_refused(self, message, **environment):
        result = self.verify(**environment)
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn(message, result.stderr)
        self.assertIn("Run scripts/build_norito_simulator.sh.", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_manifest_names_native_inputs_and_dirty_source(self):
        manifest = self.manifest()
        self.assertFalse(manifest["source_tree_dirty"])
        self.assertEqual(manifest["native_bridge_abi_version"], 34)
        self.assertEqual(manifest["source_commit"], "c" * 40)
        self.assertEqual(manifest["archive_sha256"], hashlib.sha256(b"archive").hexdigest())
        self.assertEqual(manifest["wallet_runtime_authority"], "application-release-v1")
        self.assertEqual(manifest["wallet_runtime_trust_ed25519_hex"], "1" * 64)
        present = {name for name, digest in manifest["source_inputs"].items() if digest}
        self.assertEqual(present, {
            "Cargo.toml", "Cargo.lock", "crates/bridge/Cargo.toml", "crates/bridge/src/lib.rs",
            "certs/root.der", "vendor/patched/src/lib.rs"})
        self.write("IrohaSwift/Sources/Client.swift", "// edited\n")
        self.assertFalse(self.manifest()["source_tree_dirty"])
        self.write("crates/bridge/src/lib.rs", "pub fn edited() {}\n")
        self.assertTrue(self.manifest()["source_tree_dirty"])

    def test_source_changed_during_build_is_not_recorded(self):
        result = self.record(started_ns=0)
        self.assertEqual(result.returncode, 1)
        self.assertIn("native source changed during the build", result.stderr)
        self.assertFalse((self.framework / "NoritoBridge.artifacts.json").exists())

    def test_only_native_changes_require_a_rebuild(self):
        self.manifest()
        self.assertEqual(self.verify().returncode, 0)
        for name in ("IrohaSwift/Sources/Client.swift", "vendor/nearby/Package.swift",
                     "crates/bridge/tests/native.rs", "target/generated.rs"):
            self.write(name, "// edited")
        self.assertEqual(self.verify().returncode, 0)
        for name in ("crates/bridge/src/lib.rs", "crates/bridge/Cargo.toml", "certs/root.der", "Cargo.lock",
                     "vendor/patched/src/lib.rs"):
            with self.subTest(name=name):
                self.write(name, "edited")
                self.assert_refused(f"was built: {name}.")
                (self.repo / name).unlink()
                self.assert_refused(f"was built: {name}.")
                self.write(name, self.FILES[name])
                self.assertEqual(self.verify().returncode, 0)
        self.write(".cargo/config.toml", "[build]\n")
        self.assert_refused("was built: .cargo/config.toml.")

    def test_cargo_inputs_and_shared_build_script_are_tracked(self):
        source = "vendor/nearby/Package.swift"
        write_dep_info(self.repo, self.dep_info, (source,))
        self.manifest()
        self.write(source, "// changed Cargo input")
        self.assert_refused(f"was built: {source}.")
        self.write(source, self.FILES[source])
        self.write(COMMON, "# changed shared setup")
        self.assert_refused(f"was built: {COMMON}.")

    def test_wallet_selection_must_match(self):
        self.manifest()
        for name, other in (("MOBILE_SDK_WALLET_RUNTIME_AUTHORITY", "cbsi-release-v1"),
                            ("MOBILE_SDK_WALLET_RUNTIME_TRUST_ED25519_HEX", "2" * 64)):
            with self.subTest(name=name):
                self.assert_refused(f"{name}={WALLET[name]}, not {other}", **{name: other})
                unselected = self.verify(**{name: None})
                self.assertEqual(unselected.returncode, 0, unselected.stderr)
                self.assertIn(f"{name} is unset; the simulator bridge uses {WALLET[name]}", unselected.stderr)

    def test_artifact_without_provenance_is_refused(self):
        manifest = self.manifest()
        for field in ("source_inputs", "wallet_runtime_authority", "wallet_runtime_trust_ed25519_hex"):
            with self.subTest(field=field):
                partial = {k: v for k, v in manifest.items() if k != field}
                (self.framework / "NoritoBridge.artifacts.json").write_text(json.dumps(partial))
                self.assert_refused("has no source or wallet record")


@unittest.skipUnless(os.name == "posix", "requires Bash and flock")
class PublicationTests(unittest.TestCase):
    """Run both shell entry points with stand-ins for the native build tools."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = Path(directory.name).resolve() / "local checkout"
        for name in (BUILDER, WRAPPER, COMMON, PROVENANCE, MODULE_MAP):
            (self.repo / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, self.repo / name)
        include = "crates/connect_norito_bridge/include"
        shutil.copytree(ROOT / include, self.repo / include)
        self.base = self.repo / "target/norito-simulator"
        self.base.mkdir(parents=True)
        self.framework = self.base / "NoritoBridge.xcframework"
        tools = self.repo / "tools"
        tools.mkdir()
        # Avoid the Xcode python3 shim resolving the fixture SDK.
        (tools / "python3").symlink_to(sys.executable)
        self.env = dict(clean_environment(), **WALLET, PATH=f"{tools}:{os.environ['PATH']}")
        for name, script in {
            "git": 'if [[ "$1" == rev-parse ]]; then echo "fixture"; fi',
            "xcrun": 'echo "fixture-sdk"',
            "cargo": """
                # Readers must be excluded before the first Cargo write.
                if scripts/with_norito_simulator.sh 2>lock-error; then exit 1; fi
                grep -q "bridge is in use" lock-error
                touch cargo-ran
                d="$CARGO_TARGET_DIR/aarch64-apple-ios-sim/debug"
                mkdir -p "$d"
                echo "fixture" > "$d/libconnect_norito_bridge.a"
                echo "lib.a: crates/connect_norito_bridge/include/NoritoBridge.h" > "$d/libconnect_norito_bridge.d"
            """,
            "xcodebuild": """
                dest="${7}/ios-arm64-simulator"
                mkdir -p "$dest"
                cp -R "$5" "$dest/"
                cp "$3" "$dest/"
            """,
            "swift": """
                test "$MOBILE_SDK_IOS_SIMULATOR_DEBUG" = 1
                test -z "${SDKROOT:-}"
                if [[ ${FAIL_CHECK:-} == swift ]]; then exit 42; fi
                if [[ ${FAIL_CHECK:-} == provenance ]]; then touch Cargo.lock; fi
            """,
        }.items():
            tool = tools / name
            tool.write_text("#!/bin/bash\nset -eu\n" + script + "\n")
            tool.chmod(0o700)

    def invoke(self, *args, **env):
        return subprocess.run(args, cwd=self.repo, env=dict(self.env, **env),
                              text=True, capture_output=True, timeout=30)

    def test_failed_preflight_restores_previous_or_removes_first_build(self):
        result = self.invoke(BUILDER, FAIL_CHECK="swift")
        self.assertEqual(result.returncode, 42, result.stderr)
        self.assertFalse(self.framework.exists())
        self.framework.mkdir()
        previous = self.framework / "previous"
        previous.write_bytes(b"working bridge")
        for check in ("swift", "provenance"):
            with self.subTest(check=check):
                result = self.invoke(BUILDER, FAIL_CHECK=check)
                self.assertNotEqual(result.returncode, 0)
                if check == "provenance":
                    self.assertIn("native sources changed", result.stderr)
                self.assertEqual(list(self.framework.iterdir()), [previous])
                self.assertEqual(previous.read_bytes(), b"working bridge")
                self.assertFalse(list(self.base.glob("stage.*")))
        result = self.invoke(BUILDER)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(previous.exists())
        self.assertTrue((self.framework / "NoritoBridge.artifacts.json").is_file())

    def test_writer_excludes_build_and_preflight_before_cargo(self):
        import fcntl

        descriptor = os.open(self.base, os.O_RDONLY)
        self.addCleanup(os.close, descriptor)
        fcntl.flock(descriptor, fcntl.LOCK_EX)
        for command in (BUILDER, WRAPPER):
            result = self.invoke(command)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("bridge is in use", result.stderr)
        self.assertFalse((self.repo / "cargo-ran").exists())

    def test_consumer_holds_shared_lock_through_command(self):
        result = self.invoke(BUILDER)
        self.assertEqual(result.returncode, 0, result.stderr)
        (self.repo / "cargo-ran").unlink()
        result = self.invoke(WRAPPER, WRAPPER)
        self.assertEqual(result.returncode, 0, result.stderr)
        result = self.invoke(WRAPPER, BUILDER)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("bridge is in use", result.stderr)
        self.assertFalse((self.repo / "cargo-ran").exists())
        result = self.invoke(BUILDER)
        self.assertEqual(result.returncode, 0, result.stderr)


@unittest.skipUnless(sys.platform == "darwin", "requires Xcode")
class SimulatorDebugTests(unittest.TestCase):
    def test_conflicting_inputs(self):
        clean = clean_environment()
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
        env = dict(clean_environment(), **WALLET)
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp).resolve() / "local checkout"
            native_source = "crates/connect_norito_bridge/src/lib.rs"
            for path in (WRAPPER, COMMON, PROVENANCE, "IrohaSwift/Package.swift",
                         "Cargo.toml", "crates/connect_norito_bridge/Cargo.toml", native_source, MODULE_MAP):
                (repo / path).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(ROOT / path, repo / path)
            artifact = repo / "target/norito-simulator/NoritoBridge.xcframework"
            library = artifact / "ios-arm64-simulator"
            headers = library / "Headers"
            include = Path("crates/connect_norito_bridge/include")
            shutil.copytree(ROOT / include, repo / include)
            shutil.copytree(repo / include, headers)
            module = headers / "module.modulemap"
            shutil.copyfile(repo / MODULE_MAP, module)
            binary = library / "libNoritoBridge.a"
            binary.write_bytes(b"fixture for manifest checks only")
            (artifact / "Info.plist").write_bytes(plistlib.dumps({
                "CFBundlePackageType": "XFWK", "XCFrameworkFormatVersion": "1.0",
                "AvailableLibraries": [dict(LibraryIdentifier=library.name, HeadersPath="Headers",
                                            LibraryPath=binary.name, BinaryPath=binary.name,
                                            SupportedPlatform="ios", SupportedPlatformVariant="simulator",
                                            SupportedArchitectures=["arm64"])],
            }))
            head = commit(repo, env)
            dep_info = Path(tmp) / "bridge.d"
            write_dep_info(repo, dep_info, (native_source,))
            subprocess.run(record_command(repo, artifact, dep_info, head, 2**63), env=env, check=True)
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
            shutil.copyfile(repo / MODULE_MAP, module)
            original = (repo / native_source).read_bytes()
            (repo / native_source).write_bytes(original + b"// uncommitted edit\n")
            rejected(f"native sources changed since the simulator bridge was built: {native_source}")
            (repo / native_source).write_bytes(original)
            env["MOBILE_SDK_WALLET_RUNTIME_AUTHORITY"] = "cbsi-release-v1"
            rejected("was built with MOBILE_SDK_WALLET_RUNTIME_AUTHORITY=application-release-v1")
            env.update(WALLET)
            commit(repo, env)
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


if __name__ == "__main__":
    unittest.main()
