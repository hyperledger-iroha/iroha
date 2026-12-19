"""Check the disposable validator suite selection without starting a daemon."""

import contextlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from scripts import validator_staking_network as gate


class ValidatorNetworkTests(unittest.TestCase):
    def test_build_requires_one_matching_cargo_target(self):
        root = Path(__file__).resolve().parents[2]
        event = {"reason": "compiler-artifact", "profile": {"test": True},
                 "target": {"name": gate.HARNESS, "kind": ["test"]}, "executable": sys.executable}
        line = json.dumps(event)
        wrong = json.dumps(event | {"profile": {"test": False}})
        with patch.object(subprocess, "run") as cargo:
            cargo.return_value.stdout = f"wrapper progress\n{wrong}\n{line}"
            self.assertEqual(gate.build(root, root / "target", "test", gate.HARNESS), sys.executable)
            command = cargo.call_args.args[0]
            self.assertIn("--locked", command)
            self.assertEqual(command[command.index("--") - 2:command.index("--")], ["--jobs", "1"])
            directory = json.dumps(event | {"executable": str(root)})
            for output in (wrong, f"{line}\n{line}", directory):
                cargo.return_value.stdout = output
                with self.assertRaises(gate.native.CheckError):
                    gate.build(root, root / "target", "test", gate.HARNESS)

    def test_main_builds_the_disposable_broker_separately(self):
        with (tempfile.TemporaryDirectory() as tmp,
              patch.object(sys, "argv", ["check"]),
              patch.object(gate, "build") as build,
              patch.object(gate, "run_networks") as run):
            paths = tuple(str(Path(tmp) / name) for name in ("node", "ceremony", "broker", "harness"))
            for path in paths:
                Path(path).touch(mode=0o700)
            build.side_effect = paths
            self.assertEqual(gate.main(), 0)
            calls = [call.args[2:] for call in build.call_args_list]
            self.assertEqual(calls, [
                ("bin", "iroha3d"),
                ("bin", "iroha3d_taira"),
                ("bin", "iroha_test_runtime_provider_broker", "--features",
                 "test-network-disposable-broker"),
                ("test", gate.HARNESS),
            ])
            self.assertEqual(run.call_args.args[2:], paths)

    def test_rejects_binary_replacement_during_build_and_modification_during_networks(self):
        for phase in ("build", "networks"):
            with (self.subTest(phase=phase), tempfile.TemporaryDirectory() as tmp,
                  patch.object(sys, "argv", ["check", "--target-dir", tmp]),
                  patch.object(gate, "build") as build,
                  patch.object(gate, "run_networks") as run,
                  contextlib.redirect_stderr(io.StringIO()) as errors):
                def produce(root, target, kind, name, *features):
                    output = target / name
                    output.touch(mode=0o700)
                    if phase == "build" and name == gate.HARNESS:
                        replacement = target / "replacement"
                        replacement.touch(mode=0o700)
                        replacement.replace(target / "iroha3d")
                    return str(output)

                build.side_effect = produce
                run.side_effect = lambda *args: Path(args[-1]).write_bytes(b"changed")
                self.assertEqual(gate.main(), 1)
                self.assertEqual(run.call_count, int(phase == "networks"))
                self.assertIn("executable changed after build", errors.getvalue())
                self.assertIn("iroha3d" if phase == "build" else gate.HARNESS, errors.getvalue())

    def test_all_six_cases_are_mandatory_and_ignored_is_a_failure(self):
        cases = [case for _, names in gate.SCENARIOS for case in names]
        self.assertEqual(len(cases), 6)
        self.assertEqual(len(set(cases)), 6)
        root = Path(__file__).resolve().parents[2]
        source = (root / "integration_tests/tests" / (gate.HARNESS + ".rs")).read_text()
        for case in cases:
            self.assertIn(f"fn {case}()", source)
        observed = []

        def libtest(args, *, env, **kwargs):
            self.assertEqual(env["TEST_NETWORK_BIN_IROHAD"], "node")
            self.assertEqual(env["TEST_NETWORK_BIN_IROHAD_TAIRA"], "ceremony")
            self.assertEqual(env["TEST_NETWORK_BIN_IROHAD_DISPOSABLE_BROKER"], "broker")
            self.assertEqual(env["IROHA_TEST_REQUIRE_NETWORK"], "1")
            self.assertEqual(env["IROHA_TEST_SKIP_BUILD"], "1")
            self.assertNotIn("IROHA_TEST_NETWORK_BASE_SEED", env)
            self.assertEqual(env["RUST_LOG"], "off")
            self.assertNotIn("RUST_TEST_NOCAPTURE", env)
            self.assertEqual(Path(env["TEST_NETWORK_TMP_DIR"]).stat().st_mode & 0o777, 0o700)
            if "--list" in args:
                output = "".join(f"{case}: test\n" for case in listed)
            else:
                self.assertIn("--exact", args)
                name = args[1]
                observed.append(name)
                skip = int(name == ignored)
                output = (f"running 1 test\ntest {name} ... {'ignored' if skip else 'ok'}\n"
                          f"test result: ok. {1-skip} passed; 0 failed; {skip} ignored; "
                          f"0 measured; 5 filtered out; finished in 0.02s\n")
            return subprocess.CompletedProcess(args, 0, stdout=output, stderr="")

        with (patch.dict("os.environ", IROHA_TEST_NETWORK_BASE_SEED="unrelated-run",
                         RUST_LOG="warn", RUST_TEST_NOCAPTURE="1"),
              patch.object(subprocess, "run", side_effect=libtest),
              contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO())):
            listed, ignored = cases[:-1], None
            with self.assertRaises(gate.native.CheckError):
                gate.run_networks(root, root / "target", "node", "ceremony", "broker", "harness")
            self.assertFalse(observed)
            listed = cases
            gate.run_networks(root, root / "target", "node", "ceremony", "broker", "harness")
            self.assertEqual(observed, cases)
            ignored = cases[0]
            with self.assertRaises(gate.native.CheckError):
                gate.run_networks(root, root / "target", "node", "ceremony", "broker", "harness")
