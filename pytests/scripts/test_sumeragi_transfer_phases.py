"""Tests for timing attribution across candidates, views, retries and process restarts."""

import json
import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from sumeragi_transfer_phases import report, scaling_timings


class TransferPhaseTests(unittest.TestCase):
    def test_scaling_uses_first_durable_statement_even_when_repeated_inside_window(self):
        instance, block, result = "00" * 32, "ab" * 32, "cd" * 32

        def event(ms, message, **fields):
            return json.dumps({
                "timestamp": f"1970-01-01T00:00:00.{ms:03d}000Z",
                "fields": {"message": "sumeragi " + message, "instance": instance, "height": 3, **fields},
            })

        earlier = f"proposal:1:{block},prepare:1:{block}:{result}"
        locked = f"{earlier},lock:1:{block}:{result}"
        cert = dict(view=1, block=block, result=result)
        observations = [
            event(1, "record durable", signed=earlier),
            event(2, "payload custody verified", block=block, origin="author", proposer=0, payload_bytes=128),
            event(3, "block worker completed", block=block, phase="execute", outcome="ok",
                  certified=False, elapsed_us=42),
            event(4, "record durable", signed=locked),
            event(6, "certified block queued", **cert),
            event(7, "block applied", **cert),
        ]
        with TemporaryDirectory() as tmp:
            log = Path(tmp) / "boot0.log"
            log.write_text("\n".join(observations))
            data = scaling_timings([log], (2, 7), instance, set())["global"]
            self.assertNotIn("durable_prepare_vote_to_durable_lock_ms", data)
            self.assertNotIn("durable_proposal_record_to_durable_prepare_vote_ms", data)
            self.assertNotIn("execution_end_to_durable_proposal_record_ms", data)
            self.assertNotIn("execution_end_to_durable_prepare_vote_ms", data)
            self.assertEqual(data["durable_lock_to_commit_queued_ms"]["sum"], 2)
            self.assertEqual(data["custody_to_apply_ms"]["sum"], 5)
            full = scaling_timings([log], (1, 7), instance, set())["global"]
            self.assertEqual(full["durable_prepare_vote_to_durable_lock_ms"]["sum"], 3)
            # An earlier vote for another view must not hide this view's first statement.
            observations[0] = event(1, "record durable", signed=earlier.replace(":1:", ":0:"))
            log.write_text("\n".join(observations))
            other = scaling_timings([log], (2, 7), instance, set())["global"]
            self.assertEqual(other["execution_end_to_durable_prepare_vote_ms"]["sum"], 1)
            self.assertEqual(other["execution_end_to_durable_proposal_record_ms"]["sum"], 1)

    def test_scaling_window_separates_attempts_and_joins_only_the_same_acquisition(self):
        primary, lane = "ab" * 32, "cd" * 32
        source = dict(process_id=9, acquisition=7, instance=lane, height=8, block="ef" * 32,
                      availability_digest="01" * 32)

        def event(ms, message, **fields):
            return json.dumps({
                "timestamp": f"1970-01-01T00:00:00.{ms:03d}000Z",
                "fields": {"message": "sumeragi " + message, **fields},
            })

        worker = dict(instance=primary, height=2, block="bb" * 32, phase="execute", outcome="ok",
                      certified=False)
        rows = [
            event(1, "payload row admitted", **{**source, "acquisition": 9}),
            event(3, "payload row admitted", **{**source, "acquisition": 9}),
            event(4, "payload custody verified", **{**source, "acquisition": 9},
                  origin="network_rows", proposer=0, payload_bytes=10),
            event(3, "payload row admitted", **{**source, "acquisition": 6}),
            event(4, "payload row admitted", **{**source, "process_id": 8}),
            event(5, "payload row admitted", **{**source, "availability_digest": "aa" * 32}),
            event(6, "payload row admitted", **source),
            event(7, "payload row admitted", **source),
            event(8, "payload custody verified", **source, origin="network_rows", proposer=0, payload_bytes=10),
            event(9, "persistence attempt", instance=lane, phase="record", outcome="retry", height=8, elapsed_us=5),
            event(10, "global proposal attempt", height=2, view=0, stage="merge", outcome="retry",
                  elapsed_us=12, demand_us=2, merge_us=10, parent_us=0, selection_us=0, assembly_us=0,
                  encoding_us=0, merge_walks=3, merge_opens=1),
            event(11, "block worker completed", **worker, elapsed_us=55),
            event(12, "block worker completed", **worker, elapsed_us=10),
            event(13, "block worker completed", **worker, elapsed_us=1000),
        ]
        with TemporaryDirectory() as tmp:
            log = Path(tmp) / "boot0.log"
            log.write_text("\n".join(rows))
            data = scaling_timings([log], (2, 12), primary, {lane})
            self.assertEqual(data["lane"]["first_row_to_custody_ms"]["sum"], 2)
            self.assertEqual(data["lane"]["record_retry_us"]["sum"], 5)
            self.assertEqual(data["build_retry"]["merge_us"]["sum"], 10)
            self.assertEqual(data["build_retry"]["merge_walks"]["sum"], 3)
            self.assertEqual(data["global"]["execute_ok_us"], {"n": 2, "sum": 65, "p50": 10, "p95": 55})
            with self.assertRaisesRegex(ValueError, "unknown instance"):
                scaling_timings([log], (2, 12), primary, set())
            log.write_text("\n".join([rows[-6], rows[-3]]))
            self.assertNotIn("first_row_to_custody_ms", scaling_timings([log], (2, 12), primary, {lane})["lane"])
            with log.open("ab") as f:
                f.truncate(64 * 1024 * 1024 + 1)
            with self.assertRaisesRegex(ValueError, "too large"):
                scaling_timings([log], (2, 12), primary, {lane})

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
        self.assertEqual(data["persistence"], [])
        self.assertEqual(data["builds"], [])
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

    def test_builds_keep_each_stage_and_retained_retry_outside_candidate_history(self):
        initial = dict(
            message="sumeragi global proposal attempt", height=3, view=1,
            stage="demand", outcome="empty", elapsed_us=10, demand_us=10, merge_us=0,
            parent_us=0, selection_us=0, assembly_us=0, encoding_us=0, merge_walks=0, merge_opens=0,
        )
        merge = {**initial, "stage": "merge", "outcome": "retry", "elapsed_us": 60,
                 "merge_us": 50, "merge_walks": 5, "merge_opens": 3}
        parent = {**merge, "stage": "parent", "outcome": "deferred", "elapsed_us": 90, "parent_us": 30}
        selection = {**parent, "stage": "selection", "elapsed_us": 110, "selection_us": 20}
        assembly = {**selection, "stage": "assembly", "outcome": "recovery_required",
                    "elapsed_us": 119, "assembly_us": 7}
        retained = {**initial, "stage": "encoding", "outcome": "ready", "elapsed_us": 31, "encoding_us": 21}
        attempts = [initial, merge, parent, selection, assembly, retained]
        worker = dict(message="sumeragi block worker completed", instance="00" * 32,
                      height=3, block="ab" * 32, phase="execute", outcome="ok",
                      certified=False, elapsed_us=25)
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            peer = base / "alice"
            peer.mkdir()
            (peer / "run-1-stdout.log").write_text("\n".join(
                json.dumps({"timestamp": "1970-01-01T00:00:00.014250Z", "fields": record})
                for record in [*attempts, worker]
            ))
            (peer / "run-2-stdout.log").write_text(json.dumps({
                "timestamp": "1970-01-01T00:00:00.015000Z", "fields": merge,
            }))
            data = report(base)
        self.assertEqual(len(data["candidates"]), 1)
        self.assertEqual(data["candidates"][0]["proposals"], [])
        self.assertEqual(data["packing"], [])
        self.assertEqual(data["persistence"], [])
        expected = [
            {"peer": "alice", "boot": "run-1-stdout.log", "end_ms": 14.25,
             **{key: value for key, value in attempt.items() if key != "message"}}
            for attempt in attempts
        ]
        expected.append({**expected[1], "boot": "run-2-stdout.log", "end_ms": 15.0})
        self.assertEqual(data["builds"], expected)

    def test_builds_reject_missing_counters_and_inconsistent_stage_times(self):
        build = dict(
            message="sumeragi global proposal attempt", height=3, view=1,
            stage="merge", outcome="retry", elapsed_us=25, demand_us=5, merge_us=15,
            parent_us=0, selection_us=0, assembly_us=0, encoding_us=0, merge_walks=8, merge_opens=4,
        )
        with TemporaryDirectory() as tmp:
            peer = Path(tmp) / "alice"
            peer.mkdir()
            log = peer / "run-1-stdout.log"
            for fields in (
                {key: value for key, value in build.items() if key != "merge_walks"},
                {key: value for key, value in build.items() if key != "encoding_us"},
                {**build, "merge_opens": -1}, {**build, "view": False},
                {**build, "elapsed_us": 19}, {**build, "parent_us": 1},
                {**build, "stage": "encoding", "encoding_us": 6},
                {**build, "stage": "demand", "merge_us": 0},
                {**build, "stage": "unknown"}, {**build, "outcome": "unknown"},
            ):
                with self.subTest(fields=fields):
                    log.write_text(json.dumps({"timestamp": "2026-01-01T00:00:00Z", "fields": fields}))
                    with self.assertRaisesRegex(ValueError, "global proposal attempt"):
                        report(Path(tmp))

    def test_persistence_retries_remain_separate_from_signing_and_candidate_history(self):
        instance, block, other = "01" * 32, "ab" * 32, "cd" * 32

        def event(ms, message, **fields):
            return json.dumps({
                "timestamp": f"1970-01-01T00:00:00.{ms:03d}250Z",
                "level": "DEBUG", "target": "iroha_core::sumeragi::driver::audit",
                "fields": {"message": "sumeragi " + message, "instance": instance, "height": 3, **fields},
            })

        worker = event(1, "block worker completed", block=block, phase="execute",
                       outcome="ok", certified=False, elapsed_us=25)
        durable = event(8, "record durable", signed=f"proposal:1:{block}")
        attempts = [
            event(2, "persistence attempt", phase="body", block=other, outcome="retry", elapsed_us=31),
            event(4, "persistence attempt", phase="body", block=other, outcome="ok", elapsed_us=0),
            event(5, "persistence attempt", phase="record", outcome="retry", elapsed_us=58),
            event(7, "persistence attempt", phase="record", outcome="ok", elapsed_us=213),
        ]
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            for peer in ("alice", "bob"):
                (base / peer).mkdir()
            log = base / "alice/run-1-stdout.log"
            log.write_text("\n".join([worker, durable]))
            before = report(base)
            log.write_text("\n".join([worker, *attempts, durable]))
            (base / "alice/run-2-stdout.log").write_text(attempts[0])
            (base / "bob/run-1-stdout.log").write_text(attempts[2])
            data = report(base)
        self.assertEqual(data["candidates"], before["candidates"])
        self.assertEqual(data["packing"], [])
        rows = data["persistence"]
        self.assertEqual(len(rows), 6)
        self.assertEqual(rows[0], {
            "peer": "alice", "boot": "run-1-stdout.log", "instance": instance,
            "height": 3, "phase": "body", "block": other, "outcome": "retry",
            "elapsed_us": 31, "end_ms": 2.25,
        })
        self.assertEqual(rows[1], {**rows[0], "outcome": "ok", "elapsed_us": 0, "end_ms": 4.25})
        self.assertEqual(rows[2], {
            "peer": "alice", "boot": "run-1-stdout.log", "instance": instance,
            "height": 3, "phase": "record", "outcome": "retry", "elapsed_us": 58, "end_ms": 5.25,
        })
        self.assertEqual(rows[3], {**rows[2], "outcome": "ok", "elapsed_us": 213, "end_ms": 7.25})
        self.assertEqual(rows[4], {**rows[0], "boot": "run-2-stdout.log"})
        self.assertEqual(rows[5], {**rows[2], "peer": "bob"})

    def test_persistence_requires_complete_unambiguous_timing_and_identity(self):
        record = dict(message="sumeragi persistence attempt", instance="01" * 32, height=3,
                      phase="record", outcome="ok", elapsed_us=10)
        with TemporaryDirectory() as tmp:
            peer = Path(tmp) / "alice"
            peer.mkdir()
            log = peer / "run-1-stdout.log"
            for change in (
                {"phase": "body"}, {"phase": "body", "block": "xyz"}, {"block": "ab" * 32},
                {"phase": "prune"}, {"outcome": "unknown"}, {"instance": "short"},
                {"height": -1}, {"elapsed_us": -1}, {"elapsed_us": 1.5},
                {"elapsed_us": True}, {"elapsed_us": 2**64},
            ):
                with self.subTest(change=change):
                    log.write_text(json.dumps({"timestamp": "2026-01-01T00:00:00Z",
                                               "fields": {**record, **change}}))
                    with self.assertRaisesRegex(ValueError, "persistence attempt"):
                        report(Path(tmp))
            log.write_text(json.dumps({"timestamp": "2026-01-01T00:00:00Z", "fields": record}))
            with self.assertRaisesRegex(ValueError, "no per-block worker audit"):
                report(Path(tmp))

    def test_missing_worker_instrumentation_is_reported(self):
        with TemporaryDirectory() as tmp:
            with self.assertRaisesRegex(ValueError, "no per-block worker audit"):
                report(Path(tmp))
