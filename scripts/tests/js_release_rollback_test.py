"""Offline incident collection tests with a local stand-in for npm."""

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).resolve().parents[1] / "js_release_rollback.sh"


class RollbackTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.work = self.root / "caller"
        self.script = self.root / "scripts" / SCRIPT.name
        self.incident = self.work / "incident reports" / "INC-1"
        self.work.mkdir()
        self.script.parent.mkdir()
        shutil.copyfile(SCRIPT, self.script)
        (self.root / "javascript" / "iroha_js").mkdir(parents=True)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        # Only the stub and local filesystem utilities are on PATH.
        for name in ("dirname", "mkdir", "tee", "mktemp", "date", "ls", "head"):
            (self.bin / name).symlink_to(shutil.which(name))
        (self.bin / "python3").symlink_to(sys.executable)
        self.npm = self.bin / "npm"
        self.npm.write_text(f"#!{sys.executable}\n" + r"""
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
assert args[:3] == ["run", "release:verify", "--"]
assert Path.cwd().parts[-2:] == ("javascript", "iroha_js")
version = args[args.index("--version") + 1]
print(f"verification log for {version}")
status = json.loads(os.environ["RESULTS"])[version]
if status in (0, 1):
    output = Path(args[args.index("--out-dir") + 1]) / f"v{version}_now"
    output.mkdir(parents=True)
    (output / "summary.json").write_text(json.dumps({"version": version, "matched": status == 0}))
    (output / "checksums.txt").write_text("test evidence")
sys.exit(status)
""")
        self.npm.chmod(0o700)

    def collect(self, results, *args):
        return subprocess.run(
            ["/bin/bash", str(self.script), "--incident", "INC-1", "--bad-version",
             "1.0.1", "--out-dir", "incident reports", *args],
            cwd=self.work, capture_output=True, text=True, timeout=20,
            env={"PATH": str(self.bin), "RESULTS": json.dumps(results)},
        )

    def test_failed_verification_collects_all_evidence_before_exiting(self):
        results = {"1.0.1": 1, "1.0.0": 0, "1.0.2": 1}
        run = self.collect(results, "--known-good", "1.0.0", "--replacement-version",
                           "1.0.2", "--verify-replacement", "--skip-staging")
        self.assertEqual(run.returncode, 1, run.stderr)
        summary = json.loads((self.incident / "summary.json").read_text())
        for label in ("bad_version", "known_good_version", "replacement_version"):
            row = summary[label]
            version = row["version"]
            self.assertEqual(row["verify_exit_status"], results[version])
            log = (self.root / row["log"]).resolve()
            self.assertEqual(log.parent, self.incident / "logs")
            self.assertEqual(log.read_text(), f"verification log for {version}\n")
            evidence = (self.root / row["evidence_dir"]).resolve()
            self.assertIn(self.incident / "evidence", evidence.parents)
            self.assertEqual(json.loads((evidence / "summary.json").read_text())["version"], version)
        self.assertFalse(any("1.0.2" in command for command in summary["recommended_actions"]))

    def test_failed_retry_cannot_reuse_old_verification(self):
        first = self.collect({"1.0.1": 0})
        self.assertEqual(first.returncode, 0, first.stderr)
        retry = self.collect({"1.0.1": 17})
        self.assertEqual(retry.returncode, 17, retry.stderr)
        row = json.loads((self.incident / "summary.json").read_text())["bad_version"]
        self.assertEqual(row["verify_exit_status"], 17)
        self.assertIsNone(row["evidence_dir"])

    def test_dry_run_never_executes_npm(self):
        self.npm.unlink()
        result = self.collect({}, "--dry-run")
        self.assertEqual(result.returncode, 0, result.stderr)
        summary = json.loads((self.incident / "summary.json").read_text())
        self.assertTrue(summary["dry_run"])
        self.assertIsNone(summary["bad_version"]["evidence_dir"])
