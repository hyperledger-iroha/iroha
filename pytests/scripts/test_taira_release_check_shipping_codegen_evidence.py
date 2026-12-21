"""Production feature evidence from required shipping codegen; no Cargo invoked."""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import MagicMock, patch

from test_taira_release_check_shipping import (
    NATIVE_BINARIES, SHIPPING, assert_shipping_flags, shipping_features,
)


SCRIPT = Path(__file__).resolve().parents[2] / "scripts/taira_release_check.py"
SPEC = importlib.util.spec_from_file_location("taira_release_check_shipping_codegen", SCRIPT)
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class ShippingCodegenEvidenceTests(unittest.TestCase):
    shipping = SHIPPING
    binaries = tuple(NATIVE_BINARIES)

    @staticmethod
    def library(name, features, *, test=False):
        return {"reason": "compiler-artifact", "target": {"name": name, "kind": ["lib"]},
                "profile": {"test": test}, "features": features}

    @staticmethod
    def binary(name):
        return {"reason": "compiler-artifact", "target": {"name": name, "kind": ["bin"]},
                "profile": {"test": False}, "executable": "/warm/" + name,
                "features": shipping_features(NATIVE_BINARIES[name])}

    def events(self):
        return [self.library("iroha_core", ["default", "json", "zk-proof-tags"]),
                self.library("iroha_core_zk", ["default", "zk-preverify"]),
                self.library("iroha_core_privacy", ["default"]),
                self.library("iroha_torii", shipping_features("iroha_torii")),
                *(self.binary(name) for name in self.binaries)]

    def build(self, events, *, settlement_route_control=False):
        child = MagicMock()
        child.stdout = io.StringIO("".join(json.dumps(event) + "\n" for event in events))
        child.wait.return_value = 0
        process = MagicMock()
        process.__enter__.return_value = child
        with patch.object(gate, "shipping_harnesses", return_value=self.shipping) as shipping, \
             patch.object(gate.subprocess, "Popen", return_value=process) as cargo, \
             patch.object(gate, "isolate_native_artifacts", return_value={}) as isolate, \
             contextlib.redirect_stdout(io.StringIO()):
            result = gate.compile_network_binaries(Path("/frozen"), {"CARGO": "/pinned/cargo"},
                                                    (77,), settlement_route_control=settlement_route_control)
        return result, shipping, cargo, isolate

    def test_required_build_verifies_all_shipping_binaries_and_protected_libraries(self):
        self.assertEqual(gate.shipping_harnesses(SCRIPT.parent.parent), self.shipping)
        _, shipping, cargo, isolate = self.build(self.events())
        shipping.assert_called_once_with(Path("/frozen"))
        isolate.assert_called_once()
        command = cargo.call_args.args[0]
        self.assertEqual(command[command.index("--manifest-path") - 1], "build")
        self.assertNotIn("check", command)
        assert_shipping_flags(self, command)
        self.assertEqual(tuple(command[index + 1] for index, arg in enumerate(command) if arg == "--bin"),
                         self.binaries)
        self.assertEqual([command[index + 1] for index, arg in enumerate(command) if arg == "-p"],
                         list(dict.fromkeys(NATIVE_BINARIES.values())))
        self.assertEqual(cargo.call_args.kwargs["pass_fds"], (77,))

    def test_shipping_executables_must_report_their_requested_features(self):
        for name, feature in (("iroha3d_taira", "profiling-endpoint"),
                              ("iroha3d_taira", "telegram-alerts"),
                              ("sorafs_external_software_signer", "external-software-signer-bin"),
                              ("iroha-taira-connect", "taira-connect-bin"),
                              ("iroha-taira-connect", "zk-proof-tags")):
            events = self.events()
            event = next(event for event in events if event["target"]["name"] == name)
            self.assertIn(feature, event["features"])
            event["features"] = [value for value in event["features"] if value != feature]
            with self.subTest(name=name, feature=feature), \
                 self.assertRaisesRegex(gate.CheckError, f"required features for {name}: {feature}"):
                self.build(events)

    def test_missing_library_evidence_fails_before_artifact_publication(self):
        for missing in gate.PRODUCTION_LIBRARY_FORBIDDEN_FEATURES:
            events = [event for event in self.events()
                      if event["target"]["name"] != missing]
            with self.subTest(missing=missing), \
                 self.assertRaisesRegex(gate.CheckError, "omitted production library feature evidence: " + missing):
                self.build(events)

    def test_fixture_feature_or_malformed_library_evidence_fails(self):
        for library, feature in gate.PRODUCTION_LIBRARY_FORBIDDEN_FEATURES.items():
            for features in (["default", feature], None, "default", ["default", None]):
                events = self.events()
                next(event for event in events if event["target"]["name"] == library)["features"] = features
                with self.subTest(library=library, features=features), self.assertRaises(gate.CheckError):
                    self.build(events)

    def test_early_feature_failure_drains_large_child_output_before_reporting(self):
        # An early invalid feature must not close Cargo's pipe while it is still
        # producing compiler events. A real child writes well beyond pipe size.
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            marker = directory / "producer-finished"
            producer = directory / "producer.py"
            forbidden = self.library("iroha_core", ["iroha-core-tests"])
            producer.write_text(
                "import json\nfrom pathlib import Path\n"
                f"print({json.dumps(json.dumps(forbidden))}, flush=True)\n"
                "for _ in range(256):\n"
                "    print(json.dumps({'reason': 'build-script-executed', 'blob': 'x' * 16384}))\n"
                f"Path({str(marker)!r}).write_text('finished')\n"
            )
            real_popen = subprocess.Popen

            def producing_child(_command, **kwargs):
                return real_popen([sys.executable, "-u", str(producer)], **kwargs)

            with patch.object(gate, "shipping_harnesses", return_value=self.shipping), \
                 patch.object(gate.subprocess, "Popen", side_effect=producing_child), \
                 patch.object(gate, "isolate_native_artifacts") as isolate, \
                 contextlib.redirect_stdout(io.StringIO()), \
                 self.assertRaisesRegex(gate.CheckError, "forbidden fixture feature"):
                gate.compile_network_binaries(Path("/frozen"), {"CARGO": "/not-used"}, ())
            self.assertEqual(marker.read_text(), "finished")
            isolate.assert_not_called()

    def test_nonproduction_library_profile_and_missing_binary_fail(self):
        events = self.events()
        next(event for event in events if event["target"]["name"] == "iroha_core")["profile"]["test"] = True
        with self.assertRaisesRegex(gate.CheckError, "non-production library profile"):
            self.build(events)
        for binary in self.binaries:
            events = [event for event in self.events() if event["target"]["name"] != binary]
            with self.subTest(binary=binary), \
                 self.assertRaisesRegex(gate.CheckError, "every required executable artifact"):
                self.build(events)

    def test_explicit_settlement_route_control_fixture_build_is_not_default_shipping_evidence(self):
        event = self.binary("iroha3d")
        event["features"] = ["default", "daemon", "test-network-private-settlement-route-control"]
        _, shipping, cargo, isolate = self.build([event], settlement_route_control=True)
        shipping.assert_not_called()
        isolate.assert_called_once()
        command = cargo.call_args.args[0]
        self.assertEqual([command[i + 1] for i, arg in enumerate(command) if arg == "--features"],
                         ["irohad/test-network-private-settlement-route-control"])


if __name__ == "__main__":
    unittest.main()
