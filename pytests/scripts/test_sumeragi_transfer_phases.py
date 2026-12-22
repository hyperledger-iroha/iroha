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
            event(1, "payload custody verified", block=other, origin="network_rows", proposer=1, payload_bytes=808),
            event(10, "payload custody verified", block=block, origin="author", proposer=0, payload_bytes=400),
            event(11, "record durable", signed=f"proposal:1:{other},prepare:0:{other}:{result}"),
            event(15, "record durable", signed=f"proposal:0:{block},prepare:0:{block}:{result}"),
            work(30, "execute", "ok", False, 12345),
            event(33, "record durable", signed=f"proposal:1:{block}"),
            event(35, "record durable", signed=f"prepare:1:{block}:{other}"),
            event(40, "record durable", signed=f"proposal:1:{block},prepare:1:{block}:{result}"),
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
        self.assertEqual([e["view"] for e in complete["proposals"]], [0, 1, 1])
        self.assertEqual(interval["custody_to_durable_proposal_record_ms"], 23)
        self.assertEqual(interval["execution_end_to_durable_proposal_record_ms"], 3)
        self.assertEqual(interval["durable_proposal_record_to_durable_prepare_vote_ms"], 7)
        for isolated in (restart, other_peer):
            self.assertIsNone(isolated["intervals"][0]["custody_to_durable_proposal_record_ms"])
            self.assertEqual(isolated["proposals"], [])
        self.assertEqual(interval["durable_prepare_vote_to_durable_lock_ms"], 5)
        self.assertEqual(interval["durable_lock_to_commit_queued_ms"], 15)
        self.assertEqual(interval["custody_to_commit_queued_ms"], 50)
        self.assertEqual(interval["commit_queued_to_apply_ms"], 20)
        self.assertEqual(interval["custody_to_apply_ms"], 70)
        self.assertEqual([w["outcome"] for w in complete["worker"]], ["ok", "deferred", "ok", "ok"])
        self.assertEqual(complete["worker"][0]["elapsed_us"], 12345)
        self.assertEqual(complete["custody"][0]["origin"], "author")
        self.assertEqual(conflicting["custody"][0]["payload_bytes"], 808)
        self.assertEqual(conflicting["intervals"], [])
        self.assertIsNone(restart["intervals"][0]["custody_to_apply_ms"])
        self.assertIsNone(other_peer["intervals"][0]["custody_to_apply_ms"])

    def test_local_packing_keeps_superseded_attempts_separate_from_signed_blocks(self):
        fields = dict(
            message="sumeragi fresh proposal packed", height=3, view=0, exec_budget_ms=500,
            input_limit=200, pending_before=32768, slots=198, candidates=4096, inspected=203,
            byte_skips=5, selected_bytes=145000, initially_selected=198, included=197,
            merged=2, wire_bytes=149000, max_bytes=16777216,
        )
        with TemporaryDirectory() as tmp:
            peer = Path(tmp) / "alice"
            peer.mkdir()
            worker = dict(message="sumeragi block worker completed", instance="00" * 32,
                          height=3, block="ab" * 32, phase="execute", outcome="ok",
                          certified=False, elapsed_us=10)
            (peer / "run-1-stdout.log").write_text("\n".join(
                json.dumps({"timestamp": "2026-01-01T00:00:00.010000Z", "fields": record})
                for record in (fields, {**fields, "included": 198}, worker)
            ))
            result = report(Path(tmp))
        self.assertEqual(len(result["candidates"]), 1)
        first, second = result["packing"]
        self.assertEqual((first["included"], second["included"]), (197, 198))
        self.assertEqual((first["peer"], first["boot"]), ("alice", "run-1-stdout.log"))
        self.assertNotIn("block", first)
        for key in fields.keys() - {"message"}:
            self.assertEqual(first[key], fields[key])

    def test_missing_worker_instrumentation_is_reported(self):
        with TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(ValueError, "no per-block worker audit"):
                report(Path(tmp))
