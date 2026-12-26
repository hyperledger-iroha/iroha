"""Check the durable staking ledger driver without starting a daemon or a build."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import tomllib
import unittest
from unittest.mock import patch

from scripts import validator_staking_ledger as ledger

NAMES = [name for _, name, _, _ in ledger.BUILDS]
CLOSING = "f0" * 32


def status(step, *, height=80, resume=None, evidence=None, network="a1" * 32):
    return {"version": 1, "network_id": network, "height": height, "step": step, "resume_at_ms": resume,
            "collected_minor": 50, "converted_minor": 0, "evidence": evidence}


def passing(filtered=9):
    return (f"\nrunning 1 test\ntest {ledger.SESSION} ... ok\n\ntest result: ok. 1 passed; 0 failed; "
            f"0 ignored; 0 measured; {filtered} filtered out; finished in 3.00s\n\n")


class LedgerTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(dir=Path.home().resolve(), prefix=".vl-")
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name) / "w"
        self.bin = self.root / "bin/1"
        for path in (self.root, self.root / "logs", self.bin):
            path.mkdir(mode=0o700, parents=True)
        digests = {}
        for name in NAMES:
            (self.bin / name).write_bytes(name.encode())
            digests[name] = hashlib.sha256(name.encode()).hexdigest()
        ledger.write_private(self.root / ledger.RELEASE, {"releases": [{
            "commit": "c0" * 20, "source_manifest": "5e" * 32, "executables": digests,
            "integration_tests": str(self.root), "from_height": 1}]})

    def run_command(self, *arguments):
        with (patch.object(sys, "argv", ["ledger", *map(str, arguments)]),
              contextlib.redirect_stdout(io.StringIO()) as output,
              contextlib.redirect_stderr(io.StringIO()) as errors):
            return ledger.main(), output.getvalue(), errors.getvalue()

    def session(self, after, output=passing(), code=0):
        def harness(command, *, env, **kwargs):
            self.calls.append((command, env))
            if after is not None:
                ledger.write_private(self.root / ledger.STATUS, after)
            return subprocess.CompletedProcess(command, code, stdout=output, stderr="step\n")
        self.calls = []
        return patch.object(subprocess, "run", side_effect=harness)

    def test_session_is_an_existing_ignored_test_with_the_same_file_names(self):
        tests = Path(__file__).resolve().parents[2] / "integration_tests/tests"
        source = (tests / f"{ledger.network.HARNESS}.rs").read_text()
        declaration = source[:source.index(f"fn {ledger.SESSION}()")].rsplit("#[test]", 1)[1]
        self.assertIn("#[ignore", declaration)
        workflow = (tests / "support/committee_ledger/workflow.rs").read_text()
        for name in ("IROHA_STAKING_LEDGER_DIR", ledger.STATUS, "pool.to", "wrapper.to", *status("x")):
            self.assertIn(name, workflow)

    def test_pinned_targets_enable_their_required_cargo_features(self):
        checkout = Path(__file__).resolve().parents[2]
        folders = {"irohad": "crates/irohad/bins", "iroha_core": "crates/iroha_core",
                   "integration_tests": "integration_tests"}
        for kind, name, package, flags in ledger.BUILDS:
            with self.subTest(name=name):
                manifest = tomllib.loads((checkout / folders[package] / "Cargo.toml").read_text())
                self.assertEqual(manifest["package"]["name"], package)
                target, = (item for item in manifest[kind] if item["name"] == name)
                enabled = set(manifest["features"].get("default", []))
                if flags:
                    option, features = flags
                    self.assertEqual(option, "--features")
                    enabled.update(features.split(","))
                self.assertFalse(set(target.get("required-features", [])) - enabled)

    def test_init_builds_in_series_and_pins_every_copy(self):
        order = []
        with tempfile.TemporaryDirectory(dir=Path.home().resolve(), prefix=".vl-") as parent:
            built = Path(parent) / "target"
            built.mkdir()

            def build(checkout, target, kind, name, *features, commit_env, package):
                self.assertEqual(commit_env["CARGO_BUILD_JOBS"], "1")
                order.append((kind, name, package, features))
                (built / name).write_bytes(name.encode() * 3)
                return str(built / name)

            root = Path(parent) / "w"
            with (patch.object(ledger.network, "build", side_effect=build),
                  patch.object(ledger.source, "workspace_source_manifest", return_value="5e" * 32) as manifest):
                code, output, errors = self.run_command("init", root)
                self.assertEqual((code, errors), (0, ""))
                self.assertEqual(order, list(ledger.BUILDS))
                self.assertEqual(manifest.call_count, len(NAMES) + 1)
                self.assertEqual(root.stat().st_mode & 0o777, 0o700)
                self.assertEqual(set(ledger.pinned(root)), set(NAMES))
                self.assertEqual(self.run_command("init", root)[0], 1)
                # A later release joins the first one instead of replacing its record.
                ledger.write_private(root / ledger.STATUS, status("charge", height=80))
                manifest.return_value = "6f" * 32
                self.assertEqual(self.run_command("repin", root)[0], 0)
                history = ledger.releases(root)
                self.assertEqual([(entry["source_manifest"], entry["from_height"]) for entry in history],
                                 [("5e" * 32, 1), ("6f" * 32, 81)])
                self.assertEqual(ledger.pinned(root)["iroha3d"], root / "bin/2/iroha3d")
                self.assertTrue((root / "bin/1/iroha3d").is_file())
                manifest.side_effect = ["1", "1", "2"]
                code, _, errors = self.run_command("init", Path(parent) / "x")
                self.assertEqual(code, 1)
                self.assertIn("sources changed while iroha3d_taira was built", errors)
            # A foundation whose build failed must never start.
            code, _, errors = self.run_command("advance", Path(parent) / "x")
            self.assertEqual(code, 1)
            self.assertIn("init did not finish", errors)

    def test_advance_runs_one_exact_pinned_session(self):
        with (self.session(status("await-activation", resume=2_000_000_000_000)),
              patch.dict(os.environ, IROHA_TEST_NETWORK_BASE_SEED="other", KURA_STORE_DIR="/other",
                         RUST_TEST_NOCAPTURE="1", TEST_NETWORK_TMP_DIR="/other")):
            code, output, errors = self.run_command("advance", self.root)
        self.assertEqual((code, errors), (0, ""))
        self.assertIn("next step at 2033-05-18T03:33:20+00:00", output)
        (command, env), = self.calls
        self.assertEqual(command, [str(self.bin / ledger.network.HARNESS), ledger.SESSION,
                                   "--exact", "--ignored", "--color", "never"])
        self.assertEqual(env["IROHA_STAKING_LEDGER_DIR"], str(self.root))
        self.assertEqual(env["TEST_NETWORK_BIN_IROHAD"], str(self.bin / "iroha3d"))
        for inherited in ("IROHA_TEST_NETWORK_BASE_SEED", "KURA_STORE_DIR", "RUST_TEST_NOCAPTURE",
                          "TEST_NETWORK_TMP_DIR"):
            self.assertNotIn(inherited, env)
        log, = (self.root / "logs").iterdir()
        self.assertEqual(log.read_text(), passing() + "step\n")

    def test_advance_before_the_real_deadline_starts_nothing(self):
        waiting = status("await-month-close", resume=1_000)
        ledger.write_private(self.root / ledger.STATUS, waiting)
        with (self.session(status("complete", evidence="evidence-90")),
              contextlib.redirect_stdout(io.StringIO())):
            self.assertEqual(ledger.advance(self.root, 999), waiting)
            self.assertEqual(self.calls, [])
            self.assertEqual(ledger.advance(self.root, 1_000)["step"], "complete")
            self.assertEqual(len(self.calls), 1)
            ledger.advance(self.root, 1_001)
            self.assertEqual(len(self.calls), 1, "a complete ledger must not be continued")

    def test_skipped_failed_or_foreign_sessions_are_not_progress(self):
        ledger.write_private(self.root / ledger.STATUS, status("charge", height=80))
        ignored = passing().replace("... ok", "... ignored").replace("1 passed; 0 failed; 0 ignored",
                                                                      "0 passed; 0 failed; 1 ignored")
        absent = ("\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; "
                  "0 measured; 10 filtered out; finished in 0.00s\n\n")
        cases = [
            ({"output": ignored}, "did not pass"), ({"output": absent}, "did not pass"),
            ({"output": ""}, "did not pass"), ({"code": 101}, "exit 101"),
            ({"after": status("charge", network="b2" * 32)}, "status of another ledger"),
            ({"after": status("charge", height=79)}, "status of another ledger"),
        ]
        for change, message in cases:
            with self.subTest(change=change):
                ledger.write_private(self.root / ledger.STATUS, status("charge", height=80))
                with self.session(**({"after": status("claim", height=81)} | change)):
                    code, _, errors = self.run_command("advance", self.root)
                self.assertEqual(code, 1)
                self.assertIn(message, errors)

    def test_changed_executable_and_shared_workspace_are_refused(self):
        with self.session(status("charge")):
            self.root.chmod(0o750)
            self.assertIn("private to its owner", self.run_command("advance", self.root)[2])
            self.root.chmod(0o700)
            (self.bin / "iroha3d").write_bytes(b"other")
            self.assertIn("pinned executable changed", self.run_command("advance", self.root)[2])
            self.assertEqual(self.calls, [])

    def test_only_one_process_continues_the_ledger(self):
        with open(self.root / "lock", "w") as held, self.session(status("charge")):
            ledger.fcntl.flock(held, ledger.fcntl.LOCK_EX)
            code, _, errors = self.run_command("advance", self.root)
        self.assertEqual(code, 1)
        self.assertIn("another process is using", errors)
        self.assertEqual(self.calls, [])

    def evidence(self):
        evidence = self.root / "evidence-90"
        for name in ("trusted", "windows"):
            (evidence / name).mkdir(parents=True)
        (evidence / "trusted/trust-anchor.nrt").write_bytes(b"anchor")
        for name in ("pool.to", "wrapper.to"):
            (self.root / name).write_bytes(name.encode())
        manifest = {"supplied_anchor_sha256": hashlib.sha256(b"anchor").hexdigest(),
                    "file": {"name": "proof.nrt", "sha256": "11" * 32},
                    "continuation": [{"name": "proof-2.nrt", "sha256": "22" * 32}]}
        ledger.write_private(evidence / "windows/manifest.json", manifest)
        return evidence, manifest

    def test_verify_requires_every_staking_conclusion_from_all_windows(self):
        ledger.write_private(self.root / ledger.STATUS, status("claim"))
        with patch.object(subprocess, "run") as tool:
            self.assertIn("no complete ledger", self.run_command("verify", self.root)[2])
            ledger.write_private(self.root / ledger.STATUS, status("complete", evidence="evidence-90"))
            evidence, manifest = self.evidence()
            tool.return_value = subprocess.CompletedProcess([], 0, stdout="{}", stderr="")
            code, output, errors = self.run_command("verify", self.root)
            self.assertEqual((code, errors), (0, ""))
            command = tool.call_args.args[0]
            self.assertEqual(command[0], str(self.bin / ledger.VERIFIER))
            windows = evidence / "windows"
            self.assertEqual([command[index + 1] for index, word in enumerate(command) if word == "--proof"],
                             [str(windows / "proof.nrt"), str(windows / "proof-2.nrt")])
            self.assertEqual([command[index + 1] for index, word in enumerate(command) if word == "--proof-sha256"],
                             ["11" * 32, "22" * 32])
            self.assertEqual(command[-4:], ["--require-staking-fees", "--require-staking-claims",
                                            "--require-staking-replay", "--require-staking-funding"])
            for name in ("pool", "wrapper"):
                self.assertEqual(command[command.index(f"--{name}-sha256") + 1],
                                 hashlib.sha256(f"{name}.to".encode()).hexdigest())
            tool.return_value = subprocess.CompletedProcess([], 1, stdout="", stderr="no funded claim")
            code, _, errors = self.run_command("verify", self.root)
            self.assertEqual(code, 1)
            self.assertIn("no funded claim", errors)
            tool.reset_mock()
            ledger.write_private(windows / "manifest.json", manifest | {"supplied_anchor_sha256": CLOSING})
            self.assertIn("not produced for this trust anchor", self.run_command("verify", self.root)[2])
            tool.assert_not_called()

    def test_status_reports_an_unfounded_ledger(self):
        self.assertEqual(self.run_command("status", self.root)[:2], (0, "not founded; run advance\n"))


if __name__ == "__main__":
    unittest.main()
