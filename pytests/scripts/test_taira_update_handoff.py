"""Check the offline updater interface without contacting signers or a deployment."""
import contextlib
import hashlib
import io
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
sys.path.insert(0, str(SCRIPTS))
import taira_update_handoff as handoff


class HandoffTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        root = Path(scratch.name).resolve()
        self.archive, self.current = root / "original", root / "next"
        self.archive.mkdir()
        self.current.mkdir()
        self.image, self.table = root / "verifier", root / "receipts"
        self.image.write_bytes(b"only read by the mocked launcher")
        self.pin = hashlib.sha256(self.image.read_bytes()).hexdigest()
        self.out = root / "new"
        self.common = [
            "--verifier", self.image, "--verifier-sha256", self.pin,
            "--archive", self.archive, "--height", 22443, "--block", "1"*64,
            "--result", "2"*64, "--receipts", self.table,
        ]
        self.rest = [
            "--current", self.current, "--first", "3"*64, "4"*64,
            "--second", "5"*64, "6"*64, "--evidence", root / "evidence",
            "--evidence-sha256", "7"*64, "--target-history", root / "readback",
        ]
        self.signatures = [root / f"slot{i}" for i in range(4)]

    def parse(self, *items):
        return handoff.parser().parse_args(list(map(str, items)))

    def test_native_arguments(self):
        head = ["--migration", self.archive, "22443", "1"*64, "2"*64, self.table]
        stage = self.parse("stage", *self.common, "--output", self.out)
        self.assertEqual(handoff.arguments(stage), [*head, "stage-history", self.out])
        consensus = self.parse("consensus", *self.common, "--output", self.out)
        self.assertEqual(handoff.arguments(consensus), [*head, "stage-consensus", self.out])
        for phase in ("prepare", "assemble", "verify"):
            sigs = self.signatures if phase == "assemble" else []
            opts = ["--signatures", *sigs] if sigs else []
            flag = "--certificate" if phase == "verify" else "--output"
            args = self.parse(phase, *self.common, *self.rest, *opts, flag, self.out)
            self.assertEqual(handoff.arguments(args), [
                *head, phase + "-handoff", self.current, "3"*64, "4"*64,
                "5"*64, "6"*64, self.rest[9], "7"*64, self.rest[13], *sigs, self.out,
            ])

    def test_distinct_paths_and_full_roster(self):
        prefix = ["assemble", *self.common, *self.rest, "--output", self.out, "--signatures"]
        for paths in (self.signatures[:3], [*self.signatures, self.image]):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                self.parse(*prefix, *paths)
        with self.assertRaisesRegex(ValueError, "four separate"):
            handoff.arguments(self.parse(*prefix, *([self.image]*4)))

    def test_no_deploy_or_missing_pin(self):
        for items in (self.common + ["--deploy"], self.common[:2] + self.common[4:]):
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                self.parse("stage", *items, "--output", self.out)

    def test_outputs_are_fresh_and_outside_proofs(self):
        for path in (self.image, self.archive / "item", self.current / "item"):
            with self.assertRaises(ValueError):
                handoff.arguments(self.parse("prepare", *self.common, *self.rest, "--output", path))

    @patch.object(handoff.subprocess, "run")
    def test_modified_binary_and_symlink_never_run(self, launch):
        args = self.parse("stage", *self.common, "--output", self.out)
        link = self.out.parent / "link"
        link.symlink_to(self.image)
        args.verifier = link
        with self.assertRaises(handoff.retry.RetryError):
            handoff.run(args)
        args.verifier = self.image
        self.image.write_bytes(b"changed")
        with self.assertRaises(handoff.retry.RetryError):
            handoff.run(args)
        launch.assert_not_called()

    def test_isolated_launcher_forwards_native_failure(self):
        args = self.parse("stage", *self.common, "--output", self.out)

        def check(cmd, **options):
            self.assertEqual(cmd[1:], handoff.arguments(args))
            self.assertNotEqual(cmd[0], self.image)
            self.assertEqual(cmd[0].read_bytes(), self.image.read_bytes())
            self.assertEqual(stat.S_IMODE(cmd[0].stat().st_mode), 0o500)
            self.assertEqual(set(options["env"]), {"PATH", "LANG"})
            self.assertEqual(options["stdin"], subprocess.DEVNULL)
            return subprocess.CompletedProcess(cmd, 17)

        with patch.object(handoff.subprocess, "run", side_effect=check):
            self.assertEqual(handoff.run(args), 17)
        self.assertFalse(self.out.exists())

    def test_updater_help_has_no_live_modes(self):
        help_text = subprocess.check_output(
            [sys.executable, "-B", SCRIPTS / "taira_update.py", "handoff", "--help"],
            text=True,
        )
        self.assertIn("stage,consensus,prepare,assemble,verify", help_text)
        self.assertNotIn("--deploy", help_text)


if __name__ == "__main__":
    unittest.main()
