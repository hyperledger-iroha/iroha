"""Check the desktop timing collector without starting validators."""

import contextlib
import csv
import io
import os
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

from scripts import mochi_quickstart as bench


def transcript(elapsed=5_000_000):
    stages = "".join(
        f"MOCHI_STAGE component=worker phase={phase} duration_us=100\n"
        for phase in bench.STAGES
    )
    return (
        f"running 1 test\ntest {bench.CASE} ... MOCHI_DESKTOP phase=workspace elapsed_us=4000\n"
        f"MOCHI_DESKTOP phase=quickstart_outcome elapsed_us={elapsed} ready=true\n"
        f"MOCHI_DESKTOP phase=ledger_observed elapsed_us={elapsed + 1000}\n"
        f"MOCHI_DESKTOP phase=four_latest_blocks elapsed_us={elapsed + 2000}\n"
        f"{stages}MOCHI_DESKTOP phase=restart_outcome elapsed_us=7000000 ready=true\n"
        "MOCHI_LIVE_STOPPED phase=Stopped running_peers=0\nok\n\n"
        "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 211 filtered out; "
        "finished in 23.51s\n"
    )


class MeasurementTests(unittest.TestCase):
    def test_strict_limit_and_validated_timing(self):
        self.assertEqual(bench.measurement(transcript(9_999_999), 0)["result"], "pass")
        self.assertEqual(bench.measurement(transcript(10_000_000), 0)["result"], "late")
        for before, after in [
            ("running_peers=0", "running_peers=1"),
            ("running 1 test", "running 0 tests"),
            ("ready=true", "ready=false"),
            ("phase=ledger_observed", "phase=workspace"),
            ("phase=validators_spawned", "phase=proof_complete"),
            ("elapsed_us=5002000", "elapsed_us=1"),
        ]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                bench.measurement(transcript().replace(before, after), 0)

    def collect(self, results):
        csv_file = io.StringIO()
        console = io.StringIO()
        replies = [subprocess.CompletedProcess([], code, output) for code, output in results]
        with (patch.dict(os.environ, MOCHI_PREVIEW_STARTUP_TIMEOUT_SECS="300"),
              patch.object(bench.subprocess, "run", side_effect=replies) as run,
              contextlib.redirect_stdout(console)):
            code = bench.campaign(Path(__file__), Path.cwd(), csv_file, [])
            self.assertEqual(run.call_count, 20)
            self.assertNotIn("MOCHI_PREVIEW_STARTUP_TIMEOUT_SECS", run.call_args.kwargs["env"])
        return code, list(csv.DictReader(io.StringIO(csv_file.getvalue()))), console.getvalue()

    def test_twenty_ordinals_and_nearest_rank(self):
        code, rows, console = self.collect([(0, transcript(i * 400_000)) for i in range(20, 0, -1)])
        self.assertEqual(code, 0)
        self.assertEqual([int(row["run"]) for row in rows], list(range(1, 21)))
        self.assertIn("p95=7.600s  max=8.000s", console)

    def test_single_late_start_fails_the_whole_campaign(self):
        code, rows, console = self.collect([(0, transcript())] * 19 + [(0, transcript(10_000_000))])
        self.assertEqual(code, 1)
        self.assertEqual(rows[-1]["result"], "late")
        self.assertIn("19/20 starts under 10 seconds", console)
        self.assertNotIn("p95=", console)

    def test_failure_is_retained_without_private_output_or_successful_p95(self):
        failure = "PRIVATE\nMOCHI_LIVE_STOPPED phase=Failed running_peers=0\n"
        code, rows, console = self.collect([(1, failure)] + [(0, transcript())] * 19)
        self.assertEqual(code, 1)
        self.assertEqual(rows[0]["result"], "failed")
        self.assertNotIn("p95=", console)
        self.assertNotIn("PRIVATE", str(rows) + console)

    def test_invalid_sample_is_preserved_and_never_retried(self):
        invalid = transcript().replace("phase=workspace", "phase=unknown")
        code, rows, console = self.collect([(0, invalid)] + [(0, transcript())] * 19)
        self.assertEqual(code, 1)
        self.assertEqual(rows[0]["result"], "invalid")
        self.assertEqual(rows[0]["workspace_us"], "")
        self.assertEqual(rows[1]["run"], "2")
        self.assertNotIn("p95=", console)

    def test_unconfirmed_cleanup_ends_the_campaign(self):
        with self.assertRaisesRegex(RuntimeError, "unconfirmed shutdown"):
            self.collect([(1, "MOCHI_LIVE_CLEANUP_UNCONFIRMED")])
