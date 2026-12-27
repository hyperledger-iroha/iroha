"""Shipping source coverage and native artifact controls; no Cargo or live inputs."""

import contextlib
import copy
from functools import cache
import io
import json
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import MagicMock, patch

import test_taira_release_check as existing
from taira_fake_libtest import executable

gate = existing.gate
ACTUAL_SHIPPING_AUDIT = gate.shipping_harnesses
ACTUAL_COMPILE_TESTS = gate.compile_test_harnesses
SHIPPING_TARGETS = (
    ("taira-launcher", "iroha3d_taira", "irohad"),
    ("cli-bin", "iroha", "iroha_cli"),
    ("sorafs-bin", "sorafs-node", "sorafs_node"),
    ("kagami", "kagami", "iroha_kagami"),
    ("attachment-sanitizer", "attachment_sanitizer", "iroha_torii"),
    ("taira-connect", "iroha-taira-connect", "iroha_torii"),
    ("taira-broker", "taira_bootle_lantern_broker", "irohad"),
    ("sorafs-governance", "sorafs_governance_dag", "irohad"),
    ("sorafs-signer", "sorafs_external_software_signer", "irohad"),
)
SHIPPING = tuple(selection for selection, _, _ in SHIPPING_TARGETS)
BINARIES = tuple((name, package) for _, name, package in SHIPPING_TARGETS)
NATIVE_BINARIES = {"iroha3d": "irohad", "iroha": "iroha_cli", **dict(BINARIES)}
SHIPPING_FEATURES = (
    "irohad/external-software-signer-bin",
    "iroha_torii/taira-connect-bin",
    "iroha_torii/zk-proof-tags",
    "irohad/telegram-alerts",
    "irohad/profiling-endpoint",
)


def assert_shipping_flags(case, command):
    case.assertEqual([command[i + 1] for i, arg in enumerate(command) if arg == "--features"],
                     [",".join(SHIPPING_FEATURES)])
    case.assertNotIn("--all-features", command)
    case.assertNotIn("--no-default-features", command)


@cache
def shipping_features(package):
    """Model Cargo's package-local features for the shared shipping build."""
    root = gate.native_package_root(existing.SCRIPT.parent.parent, package)
    features = tomllib.loads((root / "Cargo.toml").read_text()).get("features", {})
    pending = ["default", *(flag.split("/")[1] for flag in SHIPPING_FEATURES
                            if flag.startswith(package + "/"))]
    enabled = set()
    while pending:
        feature = pending.pop()
        if feature in features and feature not in enabled:
            enabled.add(feature)
            pending.extend(features[feature])
    return tuple(sorted(enabled))


def shipping_source(root):
    (root / "scripts").mkdir(exist_ok=True)
    (root / "scripts/taira_release.py").write_text("BINARIES = " + repr(BINARIES) + "\n")
    # Preserve shared targets and feature dependencies in one real manifest per package.
    for package in dict.fromkeys(package for _, package in BINARIES):
        directory = gate.native_package_root(root, package)
        directory.mkdir(parents=True, exist_ok=True)
        source = gate.native_package_root(existing.SCRIPT.parent.parent, package)
        manifest = (source / "Cargo.toml").read_text()
        (directory / "Cargo.toml").write_text(manifest)
        for target in tomllib.loads(manifest)["bin"]:
            if (target["name"], package) in BINARIES:
                entry = directory / target["path"]
                entry.parent.mkdir(parents=True, exist_ok=True)
                entry.write_text("fn main() {}\n")


class ShippingSourceTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        shipping_source(self.root)

    def test_real_shipping_table_manifests_and_defaults_have_exact_native_coverage(self):
        self.assertEqual(gate.SHIPPING_FEATURES, SHIPPING_FEATURES)
        self.assertEqual(ACTUAL_SHIPPING_AUDIT(existing.SCRIPT.parent.parent), SHIPPING)
        self.assertEqual(ACTUAL_SHIPPING_AUDIT(self.root), SHIPPING)
        self.assertTrue({"daemon", "external-software-signer-bin", "telegram-alerts", "profiling-endpoint"}
                        .issubset(shipping_features("irohad")))
        self.assertTrue({"app_api", "connect", "taira-connect-bin", "zk-proof-tags"}
                        .issubset(shipping_features("iroha_torii")))
        self.assertEqual(gate.selected_regression_count("full"), existing.reviewed_regression_count(gate, "full"))

    def test_new_shipping_target_requires_explicit_early_coverage(self):
        table = self.root / "scripts/taira_release.py"
        table.write_text("BINARIES = " + repr(BINARIES + (("new-bin", "new_package"),)) + "\n")
        with self.assertRaisesRegex(gate.CheckError, "lacks exact early native coverage"):
            ACTUAL_SHIPPING_AUDIT(self.root)

    def test_missing_wrong_or_duplicate_native_target_is_rejected(self):
        for replacement in (None, ("wrong", "kagami", "bin", ["-p", "other", "--bin", "kagami"]),
                            ("wrong", "kagami", "lib", ["-p", "iroha_kagami", "--lib"])):
            targets = dict(gate.HARNESS_TARGETS)
            if replacement is None:
                del targets["kagami"]
            else:
                targets["kagami"] = replacement
            with self.subTest(replacement=replacement), patch.dict(gate.HARNESS_TARGETS, targets, clear=True):
                with self.assertRaisesRegex(gate.CheckError, "lacks exact early native coverage"):
                    ACTUAL_SHIPPING_AUDIT(self.root)
        with patch.dict(gate.HARNESS_TARGETS, {"duplicate": gate.HARNESS_TARGETS["kagami"]}):
            with self.assertRaisesRegex(gate.CheckError, "lacks exact early native coverage"):
                ACTUAL_SHIPPING_AUDIT(self.root)

    def test_manifest_package_binary_and_path_drift_is_rejected(self):
        path = self.root / "crates/iroha_kagami/Cargo.toml"
        original = path.read_text()
        for changed in (original.replace('name = "iroha_kagami"', 'name = "other"'),
                        original.replace('name = "kagami"', 'name = "other"'),
                        original.replace('src/main.rs', 'src/absent.rs'),
                        original.replace('src/main.rs', '../outside.rs')):
            with self.subTest(changed=changed):
                path.write_text(changed)
                with self.assertRaises(gate.CheckError):
                    ACTUAL_SHIPPING_AUDIT(self.root)
        path.write_text(original)
        self.assertEqual(ACTUAL_SHIPPING_AUDIT(self.root), SHIPPING)

    def test_default_and_explicit_shipping_features_must_resolve_in_their_owners(self):
        torii = gate.native_package_root(self.root, "iroha_torii") / "Cargo.toml"
        original = torii.read_text()
        torii.write_text(original.replace('default = ["node-api"]', 'default = []'))
        with self.assertRaisesRegex(gate.CheckError, "requires unselected features: attachment_sanitizer"):
            ACTUAL_SHIPPING_AUDIT(self.root)
        torii.write_text(original)
        for qualified in SHIPPING_FEATURES:
            package, feature = qualified.split("/")
            manifest = gate.native_package_root(self.root, package) / "Cargo.toml"
            original = manifest.read_text()
            with self.subTest(feature=qualified):
                manifest.write_text(original.replace(feature + " =", "missing-feature ="))
                with self.assertRaisesRegex(gate.CheckError, "missing shipping feature: " + qualified):
                    ACTUAL_SHIPPING_AUDIT(self.root)
            manifest.write_text(original)
        for feature, binary in (("irohad/external-software-signer-bin", "sorafs_external_software_signer"),
                                ("iroha_torii/taira-connect-bin", "iroha-taira-connect")):
            remaining = tuple(flag for flag in SHIPPING_FEATURES if flag != feature)
            with self.subTest(feature=feature), patch.object(gate, "SHIPPING_FEATURES", remaining), \
                 self.assertRaisesRegex(gate.CheckError, "requires unselected features: " + binary):
                ACTUAL_SHIPPING_AUDIT(self.root)

    def test_focused_connect_harness_selects_only_torii_shipping_features(self):
        self.assertEqual(gate.native_harness_selection(("taira-connect",)), [
            "-p", "iroha_torii", "--bin", "iroha-taira-connect",
            "--features", "iroha_torii/taira-connect-bin,iroha_torii/zk-proof-tags",
        ])
        self.assertNotIn("--features", gate.native_harness_selection(("attachment-sanitizer",)))

    def test_nonliteral_duplicate_or_malformed_shipping_table_is_rejected_without_execution(self):
        path = self.root / "scripts/taira_release.py"
        for source in ("BINARIES = unavailable()\n", "BINARIES = ()\n",
                       "BINARIES = (('a', '../outside'),)\n",
                       "BINARIES = " + repr(BINARIES) + "\nBINARIES = ()\n"):
            with self.subTest(source=source):
                path.write_text(source)
                with self.assertRaises(gate.CheckError):
                    ACTUAL_SHIPPING_AUDIT(self.root)

    def test_invalid_exported_macro_path_is_checked_even_on_linux_only_source(self):
        path = self.root / "crates/iroha_kagami/src/linux.rs"
        path.write_text('#[cfg(target_os = "linux")] fn example() { norito :: json :: json!({}); }')
        with self.assertRaisesRegex(gate.CheckError, "invalid Norito JSON macro path"):
            ACTUAL_SHIPPING_AUDIT(self.root)
        path.write_text('#[cfg(target_os = "linux")] fn example() { norito::json!({}); }')
        self.assertEqual(ACTUAL_SHIPPING_AUDIT(self.root), SHIPPING)


class ShippingArtifactTests(unittest.TestCase):
    make_fixture_writable = existing.NativeArtifactIsolationTests.make_fixture_writable
    artifact = existing.NativeArtifactIsolationTests.artifact

    def setUp(self):
        existing.NativeArtifactIsolationTests.setUp(self)
        shipping_source(self.source)
        self.executed = self.directory / "executed"
        self.names = {"cli": "cli_fixture", "kagami": gate.KAGAMI_STAGES[0][1][0],
                      "network": "network_fixture"}
        self.events = {}
        for selection in (*SHIPPING, "network", "cli"):
            name = self.names.get(selection)
            payload = executable([name] if name is not None else [], self.executed).encode()
            _, _, event = self.artifact(selection, payload)
            self.events[selection] = event
        self.checkpoint = None
        self.observations = []
        self.missing = None
        self.wrong_manifest = False
        self.network_failure = False
        self.network_calls = 0
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        existing.isolate_stage_fixture(stack)
        stack.enter_context(patch.object(gate, "STAGES", (("CLI", (self.names["cli"],)),)))
        stack.enter_context(patch.object(gate, "KAGAMI_STAGES", (("Kagami", (self.names["kagami"],)),)))
        stack.enter_context(patch.object(gate, "NETWORK_STAGES", (("network", (self.names["network"],)),)))
        stack.enter_context(patch.object(gate, "shipping_harnesses", wraps=ACTUAL_SHIPPING_AUDIT))
        for name in ("run_lifecycle_source_checks", "require_network_fixture_capacity",
                     "check_shipping_binaries", "check_test_harnesses"):
            stack.enter_context(patch.object(gate, name))
        stack.enter_context(patch.object(gate, "native_artifact_guard", side_effect=lambda *_: contextlib.nullcontext()))
        stack.enter_context(patch.object(gate.shutil, "disk_usage", return_value=MagicMock(free=1024**4)))
        self.compiler = stack.enter_context(patch.object(gate, "compile_test_harnesses", side_effect=self.build))
        stack.enter_context(patch.object(gate, "run_network_checks", side_effect=self.network))

    def build(self, root, env, *, harnesses, lock_fds):
        self.assertEqual(harnesses, ("kagami", "network", "cli", *(s for s in SHIPPING if s != "kagami")))
        events = copy.deepcopy([self.events[name] for name in harnesses if name != self.missing])
        if self.wrong_manifest:
            events[0]["manifest_path"] = str(self.source / "crates/wrong/Cargo.toml")
        child = MagicMock()
        child.stdout = io.StringIO("\n".join(json.dumps(event) for event in events))
        child.wait.return_value = 0
        process = MagicMock()
        process.__enter__.return_value = child
        with patch.object(gate.subprocess, "Popen", return_value=process) as cargo:
            result = ACTUAL_COMPILE_TESTS(root, env, harnesses=harnesses, lock_fds=lock_fds)
        command = cargo.call_args.args[0]
        for name, package in BINARIES:
            self.assertIn(package, command)
            self.assertIn(name, command)
        assert_shipping_flags(self, command)
        self.assertEqual(command.count("--no-run"), 1)
        self.observations.append(result.observations)
        return result

    def network(self, root, fixture, env, lock_fds, *, harness, stages, inventories):
        self.network_calls += 1
        # Compile-only shipping copies and the completed priority CLI copy are
        # released before shipping codegen; the deferred Kagami copy stays frozen.
        for row in self.observations[-1]:
            self.assertEqual(Path(row["path"]).exists(),
                             row["selection"] in {"network", "kagami"})
        self.assertIsNone(self.checkpoint)
        self.assertEqual(stages, gate.NETWORK_STAGES)
        self.assertEqual(inventories, {
            row["path"]: self.names[row["selection"]] + ": test\n"
            for row in self.observations[-1] if row["selection"] in self.names
        })
        gate.run_stages(harness, fixture, env, stages, lock_fds, inventories=inventories)
        if self.network_failure:
            raise gate.CheckError("fixture network failure")

    def run_gate(self):
        def update(value):
            self.checkpoint = copy.deepcopy(value)
        gate.run_checks(self.source, qualification_scope="full",
                        environment=self.env | {"CARGO_HOME": str(self.directory)},
                        source_commit="a" * 40, completed_independent_checks=self.checkpoint,
                        update_independent_checks=update)

    def test_shipping_compile_only_artifacts_are_required_released_and_never_counted_as_tests(self):
        self.run_gate()
        self.compiler.assert_called_once()
        self.assertEqual({row["selection"] for row in self.checkpoint["artifacts"]}, {"cli", "kagami"})
        self.assertEqual(self.executed.read_text().splitlines(),
                         [self.names[name] for name in ("cli", "network", "kagami")])
        self.assertTrue(all(not Path(row["path"]).exists() for row in self.observations[-1]))

    def test_missing_shipping_artifacts_or_wrong_manifest_stop_before_any_test(self):
        for missing in (*SHIPPING, None):
            wrong = missing is None
            with self.subTest(missing=missing, wrong=wrong):
                self.missing, self.wrong_manifest = missing, wrong
                with self.assertRaises(gate.CheckError):
                    self.run_gate()
                self.assertFalse(self.executed.exists())
                self.assertIsNone(self.checkpoint)
        self.assertEqual(self.network_calls, 0)

    def test_network_retry_recompiles_shipping_closure_and_reuses_only_exact_selected_pass(self):
        self.network_failure = True
        with self.assertRaisesRegex(gate.CheckError, "fixture network failure"):
            self.run_gate()
        self.assertIsNone(self.checkpoint)
        self.network_failure = False
        self.run_gate()
        self.assertEqual(self.compiler.call_count, 2)
        self.assertEqual(self.executed.read_text().splitlines(),
                         [self.names[name] for name in ("cli", "network", "cli", "network", "kagami")])
        self.missing = "sorafs-bin"
        with self.assertRaises(gate.CheckError):
            self.run_gate()
        self.assertEqual(self.network_calls, 2)


class NativeShippingGraphTests(unittest.TestCase):
    make_fixture_writable = existing.NativeArtifactIsolationTests.make_fixture_writable
    artifact = existing.NativeArtifactIsolationTests.artifact
    process = existing.NativeArtifactIsolationTests.process

    def setUp(self):
        existing.NativeArtifactIsolationTests.setUp(self)
        shipping_source(self.source)
        self.selections = ("iroha3d", "iroha", *(s for s in SHIPPING if s != "cli-bin"))
        self.events = []
        self.metadata.return_value = {package for _, package in BINARIES}
        for selection in self.selections:
            _, _, event = self.artifact(selection)
            event["profile"]["test"] = False
            package = NATIVE_BINARIES[event["target"]["name"]]
            event["features"] = shipping_features(package)
            self.events.append(event)
        self.library_events = existing.production_library_events()
        for event in self.library_events:
            if event["target"]["name"] == "iroha_torii":
                event["features"] = shipping_features("iroha_torii")
            elif event["target"]["name"] == "iroha_core":
                event["features"].append("zk-proof-tags")
        shipping = patch.object(gate, "shipping_harnesses", wraps=ACTUAL_SHIPPING_AUDIT)
        shipping.start()
        self.addCleanup(shipping.stop)

    def test_one_normal_build_matches_shipping_packages_and_keeps_fixture_launcher(self):
        with patch.object(gate.subprocess, "Popen", return_value=self.process(
                [*self.library_events, *self.events])) as cargo:
            copies = gate.compile_network_binaries(self.source, self.env, (77,))
        self.assertEqual(set(copies), set(self.selections))
        self.assertTrue(all(Path(path).exists() for path in copies.values()))
        self.assertTrue(all(row["cargo_artifact"]["profile"]["test"] is False
                            for row in copies.observations))
        command = cargo.call_args.args[0]
        self.assertEqual([command[i + 1] for i, value in enumerate(command) if value == "-p"],
                         ["irohad", "iroha_cli", "sorafs_node", "iroha_kagami", "iroha_torii"])
        self.assertEqual([command[i + 1] for i, value in enumerate(command) if value == "--bin"],
                         list(NATIVE_BINARIES))
        assert_shipping_flags(self, command)
        self.assertEqual(command.count("build"), 1)
        self.assertEqual(cargo.call_count, 1)
        self.assertEqual(cargo.call_args.kwargs["pass_fds"], (77,))

    def test_focused_build_audits_all_binaries_but_keeps_the_signer_out_of_the_fixture(self):
        required = {"iroha3d", "iroha", "taira-launcher", "kagami"}
        events = [event for name, event in zip(self.selections, self.events, strict=True) if name in required]
        with patch.object(gate.subprocess, "Popen", return_value=self.process(
                [*self.library_events, *events])) as cargo:
            copies = gate.compile_network_binaries(self.source, self.env, (77,), focused_fixture=True)
        self.assertEqual(set(copies), required)
        command = cargo.call_args.args[0]
        self.assertEqual([command[i + 1] for i, value in enumerate(command) if value == "--bin"],
                         ["iroha3d", "iroha", "iroha3d_taira", "kagami"])
        self.assertNotIn("--features", command)

    def test_missing_or_test_only_shipping_binary_prevents_native_network_build_success(self):
        for missing in range(len(self.events)):
            for test_only in (False, True):
                events = copy.deepcopy(self.events)
                if test_only:
                    events[missing]["profile"]["test"] = True
                else:
                    del events[missing]
                with self.subTest(missing=missing, test_only=test_only), \
                     patch.object(gate.subprocess, "Popen", return_value=self.process(
                         [*self.library_events, *events])):
                    with self.assertRaisesRegex(gate.CheckError, "every required executable artifact"):
                        gate.compile_network_binaries(self.source, self.env, (77,))
        self.assertEqual(list(self.target.glob("taira-native-artifacts-*")), [])


if __name__ == "__main__":
    unittest.main()
