"""Tests for timing attribution across candidates, views, retries and process restarts."""

import json
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from sumeragi_transfer_phases import report


class TransferPhaseTests(unittest.TestCase):
    def test_results_join_only_the_same_peer_boot_candidate_view_and_result(self):
        block, other, result = ("ab" * 32, "cd" * 32, "ef" * 32)
        instance = "00" * 32

        def event(ms, message, **fields):
            return json.dumps({
                "timestamp": f"2026-01-01T00:00:00.{ms:03d}000Z",
                "fields": {"message": "sumeragi " + message, "instance": instance, "height": 3, **fields},
            })

        def work(ms, phase, outcome, certified, elapsed):
            return event(ms, "block worker completed", block=block, phase=phase, outcome=outcome,
                         certified=certified, elapsed_us=elapsed)

        rows = [
            event(1, "payload custody verified", block=other),
            event(10, "payload custody verified", block=block),
            event(11, "record durable", signed=f"prepare:0:{other}:{result}"),
            event(15, "record durable", signed=f"prepare:0:{block}:{result}"),
            work(30, "execute", "ok", False, 12345),
            event(35, "record durable", signed=f"prepare:1:{block}:{other}"),
            event(40, "record durable", signed=f"prepare:1:{block}:{result}"),
            event(45, "record durable", signed=f"prepare:1:{block}:{result},lock:1:{block}:{result}"),
            event(60, "certified block queued", block=block, result=result, view=1),
            work(70, "append", "deferred", True, 104),
            work(79, "append", "ok", True, 125),
            event(80, "block applied", block=block, result=result, view=1),
            work(81, "publish", "ok", True, 151),
        ]
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            peer = base / "alice"
            peer.mkdir()
            (peer / "run-1-stdout.log").write_text("\n".join(rows))
            (peer / "run-2-stdout.log").write_text(rows[-2])
            other_peer = base / "bob"
            other_peer.mkdir()
            (other_peer / "run-1-stdout.log").write_text(rows[-2])
            data = report(base)
        self.assertEqual(len(data["logs"]), 3)
        complete, conflicting, restart, other_peer = data["candidates"]
        interval = complete["intervals"][0]
        self.assertEqual(interval["custody_to_execution_end_ms"], 20)
        self.assertEqual(interval["execution_end_to_durable_prepare_vote_ms"], 10)
        self.assertEqual(interval["durable_prepare_vote_to_durable_lock_ms"], 5)
        self.assertEqual(interval["durable_lock_to_commit_queued_ms"], 15)
        self.assertEqual(interval["custody_to_commit_queued_ms"], 50)
        self.assertEqual(interval["commit_queued_to_apply_ms"], 20)
        self.assertEqual(interval["custody_to_apply_ms"], 70)
        self.assertEqual([w["outcome"] for w in complete["worker"]], ["ok", "deferred", "ok", "ok"])
        self.assertEqual(complete["worker"][0]["elapsed_us"], 12345)
        self.assertEqual(conflicting["intervals"], [])
        self.assertIsNone(restart["intervals"][0]["custody_to_apply_ms"])
        self.assertIsNone(other_peer["intervals"][0]["custody_to_apply_ms"])

    def test_missing_worker_instrumentation_is_reported(self):
        with TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(ValueError, "no per-block worker audit"):
                report(Path(tmp))
