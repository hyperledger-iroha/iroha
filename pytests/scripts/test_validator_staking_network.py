"""Check the disposable validator suite selection without starting a daemon."""

import contextlib
import hashlib
import io
import json
import os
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
                def produce(root, target, kind, name, *features, commit_env):
                    self.assertIsNone(commit_env)
                    output = target / name
                    output.touch(mode=0o700)
                    if phase == "build" and name == gate.HARNESS:
                        replacement = target / "replacement"
                        replacement.touch(mode=0o700)
                        replacement.replace(target / "iroha3d")
                    return str(output)

                build.side_effect = produce
                run.side_effect = lambda *args, env: Path(args[-1]).write_bytes(b"changed")
                self.assertEqual(gate.main(), 1)
                self.assertEqual(run.call_count, int(phase == "networks"))
                self.assertIn("executable changed after build", errors.getvalue())
                self.assertIn("iroha3d" if phase == "build" else gate.HARNESS, errors.getvalue())

    def test_commit_mode_checks_each_build_and_reports_only_a_complete_run(self):
        commit = "a1" * 20
        names = ["iroha3d", "iroha3d_taira", "iroha_test_runtime_provider_broker", gate.HARNESS]
        for dirty_at in (None, 0, 1, 2, 3, 4, 5):
            with (self.subTest(dirty_at=dirty_at), tempfile.TemporaryDirectory() as tmp,
                  patch.object(sys, "argv", ["check", "--target-dir", tmp, "--require-commit", commit]),
                  patch.dict(os.environ, GIT_DIR="/other", GIT_WORK_TREE="/elsewhere",
                             GIT_INDEX_FILE="/another", VERGEN_GIT_SHA="local-fast-build",
                             IROHA_GIT_COMMIT_HASH=commit),
                  patch.object(gate.native, "run_stages") as stages,
                  contextlib.redirect_stdout(io.StringIO()) as output,
                  contextlib.redirect_stderr(io.StringIO()) as errors):
                built = []
                checks = 0

                def command(args, *, cwd, env, **kwargs):
                    nonlocal checks
                    self.assertFalse({"GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"} & env.keys())
                    self.assertEqual(env["VERGEN_GIT_SHA"], commit)
                    if args[0] == "git":
                        if "--show-toplevel" in args:
                            data = os.fsencode(cwd) + b"\n"
                        elif "HEAD^{commit}" in args:
                            data = commit.encode() + b"\n"
                        else:
                            self.assertIn("--untracked-files=all", args)
                            self.assertIn("--porcelain=v1", args)
                            self.assertEqual(len(built) + stages.call_count, checks)
                            data = b"?? unexpected.rs\0" if dirty_at == checks else b""
                            checks += 1
                        return subprocess.CompletedProcess(args, 0, stdout=data)

                    self.assertEqual(args[0], str(cwd / "scripts/cargo_fast.sh"))
                    kind = "test" if "--test" in args else "bin"
                    name = args[args.index("--" + kind) + 1]
                    built.append(name)
                    package = cwd / ("integration_tests" if kind == "test" else "crates/irohad/bins")
                    source = package / ("tests" if kind == "test" else "src/bin") / f"{name}.rs"
                    binary = Path(tmp).resolve() / name
                    binary.touch(mode=0o700)
                    binary.write_bytes(name.encode())
                    event = {"reason": "compiler-artifact", "executable": str(binary),
                             "manifest_path": str(package / "Cargo.toml"), "profile": {"test": kind == "test"},
                             "target": {"kind": [kind], "name": name, "src_path": str(source)}}
                    return subprocess.CompletedProcess(args, 0, stdout=json.dumps(event))

                with patch.object(subprocess, "run", side_effect=command):
                    self.assertEqual(gate.main(), int(dirty_at is not None), errors.getvalue())
                self.assertEqual(built, names[:dirty_at])
                self.assertEqual(stages.call_count, int(dirty_at in (None, 5)))
                if dirty_at is not None:
                    self.assertIn("must be clean", errors.getvalue())
                    self.assertEqual(output.getvalue(), "")
                else:
                    self.assertEqual(checks, 6)
                    self.assertNotIn("GIT_DIR", stages.call_args.args[2])
                    self.assertIn(f"clean commit {commit}", output.getvalue())
                    for name in names:
                        digest = hashlib.sha256(name.encode()).hexdigest()
                        self.assertIn(f"{name} sha256 {digest}", output.getvalue())

    def test_commit_mode_rejects_malformed_or_foreign_commit_before_cargo(self):
        for commit in ("HEAD", "a" * 39, "A" * 40, "b" * 40):
            with (self.subTest(commit=commit), patch.object(sys, "argv", ["check", "--require-commit", commit]),
                  patch.dict(os.environ, IROHA_GIT_COMMIT_HASH=commit), patch.object(gate, "build") as build,
                  patch.object(subprocess, "run") as git, contextlib.redirect_stderr(io.StringIO()) as errors):
                root = Path(gate.__file__).resolve().parents[1]
                git.side_effect = [subprocess.CompletedProcess([], 0, stdout=os.fsencode(root) + b"\n"),
                                   subprocess.CompletedProcess([], 0, stdout=b"a" * 40 + b"\n")]
                self.assertEqual(gate.main(), 1)
                self.assertIn("differs from required" if commit == "b" * 40 else "full lowercase", errors.getvalue())
                build.assert_not_called()

    def test_commit_mode_rejects_wrong_cargo_source_or_output(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(subprocess, "run") as cargo:
            root = Path(tmp).resolve()
            target = root / "target"
            target.mkdir()
            binary = target / "iroha3d"
            binary.touch(mode=0o700)
            package = root / "crates/irohad/bins"
            event = {"reason": "compiler-artifact", "executable": str(binary),
                     "manifest_path": str(package / "Cargo.toml"), "profile": {"test": False},
                     "target": {"name": "iroha3d", "kind": ["bin"], "src_path": str(package / "src/bin/iroha3d.rs")}}
            for change in ({"manifest_path": str(root / "Cargo.toml")},
                           {"target": event["target"] | {"src_path": str(root / "wrong.rs")}},
                           {"executable": str(Path(sys.executable).resolve())}):
                cargo.return_value.stdout = json.dumps(event | change)
                with self.assertRaisesRegex(gate.native.CheckError, "unexpected Cargo"):
                    gate.build(root, target, "bin", "iroha3d", commit_env={})

    def test_commit_mode_rejects_changes_while_hashing(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "daemon"
            binary.touch(mode=0o700)
            identity = gate.native.native_test_output_identity(binary.stat())

            def mutate(stream, algorithm):
                binary.write_bytes(b"changed")
                return hashlib.new(algorithm, stream.read())

            with (patch.object(hashlib, "file_digest", side_effect=mutate),
                  self.assertRaisesRegex(gate.native.CheckError, "changed while hashing")):
                gate.executable_sha256(str(binary), identity)
            with self.assertRaisesRegex(gate.native.CheckError, "changed before hashing"):
                gate.executable_sha256(str(binary), identity)

    def test_all_ten_cases_are_mandatory_and_ignored_is_a_failure(self):
        cases = [case for _, names in gate.SCENARIOS for case in names]
        self.assertEqual(len(cases), 10)
        self.assertEqual(len(set(cases)), 10)
        self.assertIn("eight_candidates_use_overlapping_nominations_to_expand_four_to_seven", cases)
        self.assertIn("three_new_stakers_expand_four_to_seven_and_certify_the_successor", cases)
        gas_case = "staking_self_bond_charges_separate_gas_asset_and_preserves_custody_after_restart"
        self.assertIn(gas_case, cases)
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
                          f"0 measured; {len(cases)-1} filtered out; finished in 0.02s\n")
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
            ignored = gas_case
            with self.assertRaises(gate.native.CheckError):
                gate.run_networks(root, root / "target", "node", "ceremony", "broker", "harness")
