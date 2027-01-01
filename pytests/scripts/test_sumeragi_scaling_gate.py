"""Unit tests of the multilane scaling gate (``scripts/sumeragi_scaling_gate.py``).

Pure parts only, on synthetic inputs: exact decimal handling and option validation, the
ten-run evidence ledger, trace measurement (throughput in the measurement window, offer to
Applied latency, nearest-rank p95), capture reductions, lane usage, the lane policy and the
verdict arithmetic against the F13 lane-sweep thresholds (each variant within 1/10 of the
global ceiling, 9/10 throughput, 5/4 p95 latency), and the ``--analyze`` path over a synthetic
finished run directory. No network is started.
"""

from __future__ import annotations

import base64
import dataclasses
import hashlib
import importlib.util
import json
import os
import signal
import subprocess
import sys
import time
from fractions import Fraction
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "sumeragi_scaling_gate.py"
SPEC = importlib.util.spec_from_file_location("sumeragi_scaling_gate_under_test", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
gate = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = gate
SPEC.loader.exec_module(gate)

NS = gate.NS


def options(**changes):
    values = dict(
        pairs=1,
        accounts=8,
        load_profile="fixed",
        offered_load_tps="20",
        warmup_s="8",
        measurement_s="40",
        drain_s="40",
        max_submission_lag_ms="12.5",
        resource_interval_ms=2000,
        resource_timeout_ms=1000,
        resource_max_start_lag_ms=500,
        status_body_bytes=32 * 1024,
        metrics_body_bytes=512 * 1024,
        journal_bytes=48 * gate.MIB,
        trace_bytes=8 * gate.MIB,
        receipt_bytes=gate.MIB,
        manifest_bytes=gate.MIB,
        report_bytes=4 * gate.MIB,
        min_latency_samples=100,
        seed_namespace="unit",
        fund="1000",
        base_api_port=19080,
        base_p2p_port=12337,
        storage_budget_mb=1024,
        validator_workers=5,
        preparation_lookahead=256,
        preparation_concurrency=8,
        preparation_ahead_ms=2000,
        max_submissions=256,
        max_in_flight=4096,
        max_status_requests=64,
        poll_interval_ms=100,
        journal_capacity=4096,
    )
    values.update(changes)
    return gate.Options(**values)


# ---------------------------------------------------------------------------------------------
# Exact arithmetic
# ---------------------------------------------------------------------------------------------


def test_p95_is_nearest_rank():
    assert gate.p95_nearest_rank([5]) == 5
    assert gate.p95_nearest_rank(list(range(1, 101))) == 95
    assert gate.p95_nearest_rank(list(range(1, 102))) == 96
    assert gate.p95_nearest_rank(list(range(100, 0, -1))) == 95
    assert gate.p95_nearest_rank([1] * 19 + [1000]) == 1
    assert gate.p95_nearest_rank([1] * 18 + [1000, 1000]) == 1000
    with pytest.raises(ValueError):
        gate.p95_nearest_rank([])


def test_nearest_rank_percentiles():
    values = list(range(1, 201))
    assert gate.percentile_nearest_rank(values, 50) == 100
    assert gate.percentile_nearest_rank(values, 99) == 198
    assert gate.percentile_nearest_rank(values, 100) == 200
    for percent in (0, 101):
        with pytest.raises(ValueError):
            gate.percentile_nearest_rank(values, percent)


def test_median_of_odd_and_even_samples():
    assert gate.median([Fraction(3), Fraction(1), Fraction(2)]) == 2
    assert gate.median([Fraction(4), Fraction(1), Fraction(2), Fraction(3)]) == Fraction(5, 2)
    assert gate.median([Fraction(7, 3)]) == Fraction(7, 3)
    with pytest.raises(ValueError):
        gate.median([])


def test_exact_decimals_and_nanoseconds():
    assert gate.exact_decimal("12.5", "x") == Fraction(25, 2)
    assert gate.ns_of_seconds("0.000000001", "x") == 1
    assert gate.ns_of_seconds("12.5", "x", 1_000_000) == 12_500_000
    for bad in ("", "-1", "1e3", "01", "1.", " 1", "1.0000000001"):
        with pytest.raises(ValueError):
            gate.exact_decimal(bad, "x")
    assert gate.decimal_text(Fraction(25, 2), 6) == "12.5"
    assert gate.decimal_text(Fraction(8333333, 1_000_000), 6) == "8.333333"
    assert gate.decimal_text(Fraction(40), 6) == "40"
    with pytest.raises(ValueError):
        gate.decimal_text(Fraction(1, 3), 6)


def test_collector_schedule_rules():
    # ceil(duration * rate): the collector's cohort count.
    assert gate.cohort_count(40 * NS, Fraction(20)) == 800
    assert gate.cohort_count(NS, Fraction(3, 2)) == 2
    assert gate.cohort_count(0, Fraction(20)) == 0
    # One quarter of the arrival period, floored to whole nanoseconds.
    assert gate.submission_lag_bound_ns(Fraction(20)) == 12_500_000
    assert gate.submission_lag_bound_ns(Fraction(30)) == 8_333_333


def test_pair_seeds_are_shared_by_the_two_variants_and_order_alternates():
    assert gate.pair_seed("ns", 1) == hashlib.sha256(b"ns:1").hexdigest()
    assert gate.pair_seed("ns", 1) != gate.pair_seed("ns", 2)
    assert gate.run_order(3) == [
        (1, "one_lane"), (1, "four_lane"),
        (2, "four_lane"), (2, "one_lane"),
        (3, "one_lane"), (3, "four_lane"),
    ]


# ---------------------------------------------------------------------------------------------
# Options and the evidence ledger
# ---------------------------------------------------------------------------------------------


@pytest.mark.parametrize("args", [
    [], ["--offered-load-tps", "15", "--warmup", "8"], ["--accounts", "16", "--offered-load-tps", "200"],
])
def test_cli_schedules_fit_the_full_evidence_ledger(args):
    plan = gate.resolve_options(gate.build_parser().parse_args(args))
    ledger = gate.evidence_budget(plan, gate.worker_static_files())
    assert len(ledger.runs) == 10
    assert 0 < ledger.total_bytes <= gate.budget.MAX_TOTAL_BYTES
    assert plan.geometry.sample_count == 41


def test_default_short_plan_is_valid_and_admitted():
    plan = options()
    gate.validate_options(plan)
    ledger = gate.evidence_budget(plan, (gate.budget.StaticFile("source.worker", 1000),))
    assert len(ledger.runs) == 10
    assert ledger.geometry.sample_count == (40 + 40) // 2 + 1
    selected = gate.budget.select_run_budget(ledger, 1, "four_lane")
    assert selected.run.run_receipt.max_bytes == gate.MIB
    assert selected.journal.label == "pair1.four_lane.journal"
    assert ledger.total_bytes <= gate.budget.MAX_TOTAL_BYTES


@pytest.mark.parametrize(
    "changes,message",
    [
        ({"pairs": 0}, "--pairs"),
        ({"pairs": 6}, "--pairs"),
        ({"accounts": 6}, "multiple of four"),
        ({"accounts": 68}, "multiple of four"),
        ({"offered_load_tps": "0"}, "positive"),
        ({"drain_s": "301"}, "--drain"),
        ({"max_submission_lag_ms": "12.500001"}, "quarter"),
        ({"offered_load_tps": "22.5", "max_submission_lag_ms": "10"}, "whole account rounds"),
        ({"measurement_s": "4", "resource_interval_ms": 200}, "latency minimum"),
        ({"resource_timeout_ms": 1001}, "resource timing"),
        ({"measurement_s": "38"}, "geometry"),
        ({"fund": "-1"}, "--fund"),
    ],
)
def test_invalid_plans_are_rejected_before_any_run(changes, message):
    with pytest.raises(ValueError, match=message):
        gate.validate_options(options(**changes))


def test_per_account_effect_bound_is_enforced():
    # 8 accounts x 1024 effects: 60 s x 150 tps = 9000 requests do not fit.
    with pytest.raises(ValueError, match="effects per account"):
        gate.validate_options(
            options(offered_load_tps="150", max_submission_lag_ms="1", warmup_s="20", measurement_s="40")
        )


def test_oversized_allocations_fail_the_ledger():
    with pytest.raises(gate.budget.BudgetError):
        gate.evidence_budget(options(journal_bytes=256 * gate.MIB), (gate.budget.StaticFile("source.worker", 1),))


def test_bounded_json_refuses_to_exceed_its_allocation(tmp_path):
    path = tmp_path / "run.json"
    assert gate.write_bounded_json(path, {"a": 1}, 100) == len(path.read_bytes())
    with pytest.raises(gate.GateError, match="allocation"):
        gate.write_bounded_json(tmp_path / "big.json", {"a": "x" * 200}, 100)
    assert not (tmp_path / "big.json").exists()


# ---------------------------------------------------------------------------------------------
# Trace measurement
# ---------------------------------------------------------------------------------------------


def trace_row(seed, cohort, sequence, offer_ns, latency_ns, height=5):
    digest = hashlib.sha256(f"{seed}:{cohort}:{sequence}".encode()).hexdigest()
    return {
        "cohort": cohort,
        "sequence": sequence,
        "logical_id": digest,
        "hash": digest.upper(),
        "scheduled_offset_ns": offer_ns,
        "offer_offset_ns": offer_ns,
        "submission_lag_ns": 0,
        "acknowledgment": {"offset_ns": offer_ns + 1, "hash": digest.upper(), "status": "Accepted", "rejection": None},
        "applied": {
            "offset_ns": offer_ns + latency_ns,
            "hash": digest.upper(),
            "scope": "global",
            "resolved_from": "state",
            "status": "Applied",
            "block_height": height,
        },
    }


def synthetic_trace(pair=1, variant="one_lane", seed="ab" * 32, warmup=2, latencies=(), period_ns=NS // 10):
    rows = [trace_row(seed, "warmup", index + 1, -40 * NS + (index - warmup) * period_ns, NS) for index in range(warmup)]
    rows += [
        trace_row(seed, "measurement", index + 1, index * period_ns, latency, height=10 + index // 10)
        for index, latency in enumerate(latencies)
    ]
    return {
        "schema": gate.TRACE_SCHEMA,
        "pair_index": pair,
        "variant": variant,
        "seed": seed,
        "clock": "monotonic_nanoseconds_relative_to_measurement_start",
        "transactions": rows,
    }


def measure(trace, warmup=2, requests=100, pair=1, variant="one_lane", seed="ab" * 32):
    return gate.measure_trace(
        trace,
        pair_index=pair,
        variant=variant,
        seed=seed,
        schedule=options(offered_load_tps="10", warmup_s=str(warmup / 10), measurement_s=str(requests / 10)),
    )


def test_trace_measurement_counts_only_requests_applied_inside_the_window():
    # 100 requests offered every 100 ms over 10 s; the last 5 apply after the window closes.
    latencies = [NS // 2] * 95 + [2 * NS] * 5
    measured = measure(synthetic_trace(latencies=latencies))
    assert measured.measurement_requests == 100
    # Offers at 9.5..9.9 s with 2 s latency apply at 11.5..11.9 s, after the 10 s window.
    assert measured.committed_in_window == 95
    assert measured.drain_committed == 5
    assert measured.throughput_tps == Fraction(95, 10)
    assert measured.p95_latency_ns == NS // 2
    assert measured.max_latency_ns == 2 * NS
    assert (measured.first_height, measured.last_height) == (10, 19)
    assert len(measured.latencies_ns) == 100
    assert measured.to_json()["throughput_tps"] == {"exact": "19/2", "decimal": 9.5}
    assert measured.to_json()["p50_latency_ms"] == 500.0
    assert measured.to_json()["p99_latency_ms"] == 2000.0


def test_trace_measurement_p95_uses_every_measurement_request_and_no_warmup():
    latencies = [NS] * 94 + [3 * NS] * 6
    measured = measure(synthetic_trace(latencies=latencies, warmup=4), warmup=4)
    assert measured.variant == "one_lane" and measured.pair_index == 1
    assert measured.p95_latency_ns == 3 * NS
    assert measured.warmup_requests == 4


@pytest.mark.parametrize(
    "mutation,message",
    [
        (lambda t: t.update(schema="iroha.sumeragi.other"), "not a scaling"),
        (lambda t: t.update(variant="four_lane"), "another pair"),
        (lambda t: t.update(pair_index=True), "trace pair"),
        (lambda t: t["transactions"][0].update(sequence=True), "trace sequence"),
        (lambda t: t["transactions"][0].update(submission_lag_ns=0.0), "submission lag"),
        (lambda t: t.update(seed="cd" * 32), "another pair"),
        (lambda t: t["transactions"].pop(), "rows"),
        (lambda t: t["transactions"].reverse(), "order"),
        (lambda t: t["transactions"][3].update(hash=t["transactions"][2]["hash"]), "hash"),
        (lambda t: t["transactions"][3]["applied"].update(scope="local"), "global"),
        (lambda t: t["transactions"][3]["applied"].update(resolved_from="cache"), "global"),
        (lambda t: t["transactions"][3]["acknowledgment"].update(status="Rejected"), "accepted"),
        (lambda t: t["transactions"][3]["acknowledgment"].update(hash="other"), "accepted"),
        (lambda t: t["transactions"][3].update(logical_id="unmatched"), "logical"),
        (lambda t: t["transactions"][3].update(scheduled_offset_ns=0), "schedule"),
        (lambda t: t["transactions"][3].update(submission_lag_ns=1), "lag"),
        (lambda t: t["transactions"][3]["applied"].update(offset_ns=41 * NS + 1), "drain"),
        (lambda t: t["transactions"][0]["applied"].update(offset_ns=0), "drain"),
        (lambda t: t["transactions"][3]["applied"].update(offset_ns=t["transactions"][3]["offer_offset_ns"]), "before"),
        (lambda t: t["transactions"][3]["applied"].update(block_height=0), "block_height"),
        (lambda t: t["transactions"][3].update(offer_offset_ns=True), "offer_offset_ns"),
        (lambda t: t["transactions"][3].update(scheduled_offset_ns=1), "scheduled offset"),
        (lambda t: t["transactions"][0].update(scheduled_offset_ns=-11 * NS), "scheduled offset"),
    ],
)
def test_malformed_or_foreign_traces_are_not_measurements(mutation, message):
    trace = synthetic_trace(latencies=[NS] * 10)
    requests = 10
    mutation(trace)
    with pytest.raises(gate.TraceError, match=message):
        measure(trace, requests=requests)


# ---------------------------------------------------------------------------------------------
# Captures, node counters, lanes
# ---------------------------------------------------------------------------------------------


def manifest(kind, sequence, rss=100, queue=3, storage=1000, entries=10, available=True):
    peers = [
        {
            "peer_id": f"peer{index}",
            "status": {"body": {"name": f"{kind}-{sequence:010}-peer-{index:04}-status.body"}, "queue_size": queue},
            "metrics": {"body": {"name": f"{kind}-{sequence:010}-peer-{index:04}-metrics.body"}},
            "process_before": {"rss_bytes": rss + index},
            "process_after": {"rss_bytes": rss + index + 1},
        }
        for index in range(4)
    ]
    return {
        "schema": gate.CAPTURE_SCHEMA,
        "kind": kind,
        "sequence": sequence,
        "available": available,
        "peers": peers,
        "aggregates": {
            "rss_before_bytes": 4 * rss,
            "rss_after_bytes": 4 * rss + 4,
            "queue_size_sum": 4 * queue,
            "queue_size_max": queue,
            "inventory": {"storage_bytes": storage, "represented_entries": entries} if available else None,
        },
    }


@pytest.mark.parametrize("mutate", [
    lambda row: row["peers"].pop(),
    lambda row: row["peers"][1].update(peer_id="peer0"),
    lambda row: row["peers"][2].pop("process_after"),
    lambda row: row["aggregates"].pop("queue_size_max"),
    lambda row: row["aggregates"].pop("inventory"),
])
def test_available_flag_cannot_replace_a_missing_peak_observation(mutate):
    manifests = [manifest("preflight", 0), manifest("sample", 1), manifest("sample", 2)]
    mutate(manifests[-1])
    assert not gate.resource_maxima(manifests, expected_samples=2)["complete"]


def test_resource_maxima_cover_preflight_and_every_sample_through_drain():
    manifests = [manifest("preflight", 0)] + [manifest("sample", seq, rss=100 * seq, queue=seq) for seq in range(1, 5)]
    result = gate.resource_maxima(manifests, expected_samples=4)
    assert result["complete"] is True
    assert result["captures"] == 5
    assert result["maxima"] == {
        "rss_bytes_sum": 1604,
        "rss_bytes_peer": 404,
        "queue_size_sum": 16,
        "queue_size_peer": 4,
        "kura_storage_bytes_sum": 1000,
        "kura_represented_entries_sum": 10,
    }


@pytest.mark.parametrize(
    "manifests",
    [
        [manifest("sample", seq) for seq in range(1, 5)],
        [manifest("preflight", 0)] + [manifest("sample", seq) for seq in (1, 2, 4)],
        [manifest("preflight", 0)] + [manifest("sample", seq, available=seq != 3) for seq in range(1, 5)],
        [manifest("preflight", 0)] + [manifest("sample", seq) for seq in range(1, 4)],
    ],
)
def test_incomplete_capture_series_are_not_complete(manifests):
    assert gate.resource_maxima(manifests, expected_samples=4)["complete"] is False


def test_capture_manifests_are_read_in_protocol_order(tmp_path):
    for kind, sequence in (("sample", 2), ("preflight", 0), ("sample", 1)):
        (tmp_path / f"{kind}-{sequence:010}.json").write_text(json.dumps(manifest(kind, sequence)))
    (tmp_path / "sample-0000000001-peer-0000-status.body").write_text("{}")
    (tmp_path / "notes.json").write_text("{}")
    assert [(item["kind"], item["sequence"]) for item in gate.capture_manifests(tmp_path)] == [
        ("preflight", 0), ("sample", 1), ("sample", 2)
    ]


def test_node_counters_come_from_the_window_edge_captures(tmp_path):
    manifests = [manifest("sample", seq) for seq in (1, 2, 3)]
    for seq, approved, blocks in ((1, 100, 10), (3, 350, 22)):
        for index in range(4):
            name = f"sample-{seq:010}-peer-{index:04}-status.body"
            (tmp_path / name).write_text(json.dumps({"txs_approved": approved + index, "blocks": blocks, "queue_size": 0}))
    window = gate.node_counter_window(tmp_path, manifests, (1, 3))
    assert window == {
        "window_samples": [1, 3],
        "peers": [{"peer": f"peer{index}", "txs_approved": 250, "blocks": 12} for index in range(4)],
    }
    assert gate.node_counter_window(tmp_path, manifests, (1, 9)) is None


def test_global_blocks_are_counted_on_the_slowest_validator():
    before = {f"peer{index}": {"committed_height": 10 + index} for index in range(4)}
    after = {f"peer{index}": {"committed_height": 50 - index} for index in range(4)}
    assert gate.committed_blocks(before, after) == 47 - 10
    after["peer2"] = None
    assert gate.committed_blocks(before, after) is None
    assert gate.committed_blocks({}, after) is None


def lanes_snapshot(heights, rescued=0, halted=False):
    return {
        f"peer{peer}": [
            {
                "record": {
                    "lane": lane, "dataspace": 0, "closing": None, "incarnation": [lane] * 32,
                    "committee": [{"peer": f"key{i}"} for i in range(4)],
                    "merged": {"height": height}, "rescued": rescued,
                },
                "instance": None if halted else {
                    "instance": f"{lane:02x}" * 32, "halted": None, "signer": f"key{peer}",
                },
            }
            for lane, height in heights.items()
        ]
        for peer in range(4)
    }


def test_stopped_peer_timings_emit_only_numeric_observations_and_leave_the_receipt_alone(tmp_path, capsys):
    instance = "ab" * 32
    record = dict(pair_index=1, variant="four_lane", lanes_after=lanes_snapshot({1: 1, 2: 2, 3: 3}),
                  status_after={f"peer{i}": {"instance": instance} for i in range(4)})
    original = json.dumps(record)
    event = dict(message="sumeragi block worker completed", instance=instance, height=3, block="cd" * 32,
                 phase="append", outcome="ok", elapsed_us=123, certified=True, extra="private fixture")
    for peer in record["status_after"]:
        (tmp_path / peer).mkdir()
        (tmp_path / peer / "boot0.log").write_text(json.dumps({
            "timestamp": "1970-01-01T00:00:00.005000Z", "fields": event,
        }))
    gate.print_phase_timings(record, (1, 10), tmp_path)
    line = capsys.readouterr().out
    assert line.startswith("phases pair 1 four_lane global ")
    assert json.loads(line.split(" ", 5)[5]) == {"append_ok_us": {"n": 4, "sum": 492, "p50": 123, "p95": 123}}
    (tmp_path / "peer3" / "boot0.log").write_text(json.dumps({
        "timestamp": "private fixture", "fields": event,
    }))
    gate.print_phase_timings(record, (1, 10), tmp_path)
    assert capsys.readouterr().out == "phases pair 1 four_lane unavailable\n"
    (tmp_path / "peer3" / "boot0.log").write_text("")
    gate.print_phase_timings(record, (1, 10), tmp_path)
    assert capsys.readouterr().out == "phases pair 1 four_lane unavailable\n"
    assert json.dumps(record) == original


def test_four_lane_run_must_advance_every_lane_frontier_and_apply_lane_blocks():
    before = lanes_snapshot({1: 0, 2: 0, 3: 0})
    after = lanes_snapshot({1: 7, 2: 9, 3: 8})
    blocks = {"1": 28, "2": 36, "3": 32}
    assert gate.lanes_used("four_lane", before, after, blocks) == (True, [])
    used, problems = gate.lanes_used("four_lane", before, lanes_snapshot({1: 7, 2: 0, 3: 8}), blocks)
    assert not used and any("lane 2 merged no new block" in item for item in problems)
    used, problems = gate.lanes_used("four_lane", before, after, {"1": 1, "2": 1})
    assert not used and any("lane 3" in item for item in problems)
    used, problems = gate.lanes_used("four_lane", before, lanes_snapshot({1: 7, 2: 9, 3: 8}, halted=True), blocks)
    assert not used and any("halted" in item for item in problems)
    used, problems = gate.lanes_used("four_lane", before, lanes_snapshot({1: 7, 2: 9}), blocks)
    assert not used and any("differ from the expected" in item for item in problems)


def test_cluster_minimum_cannot_mask_one_stalled_or_missing_peer():
    before = lanes_snapshot({1: 0, 2: 0, 3: 0})
    after = lanes_snapshot({1: 2, 2: 2, 3: 2})
    applied = {"1": 2, "2": 2, "3": 2}
    before["peer3"][0]["record"]["merged"]["height"] = 2
    assert not gate.lanes_used("four_lane", before, after, applied)[0]
    before["peer3"][0]["record"]["merged"]["height"] = 0
    after["peer3"][0]["instance"]["instance"] = "recreated"
    assert not gate.lanes_used("four_lane", before, after, applied)[0]
    after.pop("peer3")
    assert not gate.lane_instances_running(after, 4)
    assert not gate.lanes_used("four_lane", before, after, applied)[0]
    assert not gate.lanes_used("one_lane", {}, {}, {})[0]


def test_lane_instances_run_only_when_every_validator_runs_every_fixed_lane():
    running = lanes_snapshot({1: 0, 2: 0, 3: 0})
    assert gate.lane_instances_running(running, 4) is True
    assert gate.lane_instances_running(lanes_snapshot({1: 0, 2: 0}), 4) is False
    assert gate.lane_instances_running(lanes_snapshot({1: 0, 2: 0, 3: 0}, halted=True), 4) is False
    running["peer2"][1]["instance"]["halted"] = "Storage"
    assert gate.lane_instances_running(running, 4) is False
    unanswered = lanes_snapshot({1: 0, 2: 0, 3: 0})
    unanswered["peer1"] = None
    assert gate.lane_instances_running(unanswered, 4) is False
    assert gate.lane_instances_running({}, 4) is False


def test_matching_four_endpoints_requires_distinct_instances_and_all_original_signers():
    before = lanes_snapshot({1: 0, 2: 0, 3: 0})
    for change in ("duplicate_instance", "duplicate_signer", "incarnation", "scope", "closing", "committee"):
        after = lanes_snapshot({1: 3, 2: 2, 3: 4})
        for peer, rows in after.items():
            if change == "duplicate_instance":
                rows[1]["instance"]["instance"] = rows[0]["instance"]["instance"]
            elif change == "duplicate_signer" and peer == "peer2":
                for row in rows:
                    row["instance"]["signer"] = "key1"
            elif change == "incarnation":
                rows[0]["record"]["incarnation"] = [9] * 32
            elif change == "scope":
                rows[0]["record"]["dataspace"] = 42
            elif change == "closing":
                rows[0]["record"]["closing"] = 42
            elif change == "committee":
                rows[0]["record"]["committee"][0]["peer"] = "foreign"
        assert not gate.lanes_used("four_lane", before, after, {"1": 4, "2": 4, "3": 4})[0], change


def test_lane_activation_commits_pings_until_the_instances_run(monkeypatch):
    before = lanes_snapshot({1: 0, 2: 0, 3: 0}, halted=True)
    after = lanes_snapshot({1: 0, 2: 0, 3: 0})
    snapshots = iter([before, before, after])
    pings = []
    net = gate.GateNetwork.__new__(gate.GateNetwork)
    monkeypatch.setattr(net, "lanes", lambda **_: next(snapshots), raising=False)
    monkeypatch.setattr(net, "advance_global_chain", lambda message, _: pings.append(message), raising=False)
    result = net.wait_for_lane_instances(4, timeout_s=60)
    assert result == {"lanes": after, "pings": 2}
    assert pings == ["scaling-lane-activation-0", "scaling-lane-activation-1"]


def test_capacity_readiness_rereads_every_peer_after_lazy_refresh(tmp_path, monkeypatch):
    net = gate.GateNetwork(tmp_path, {}, 4, 1, 17000, 18000)
    slots = iter([0, 0, 11, 0, 11, 11, 11, 11])
    ports = []
    bounds = []

    def fetch(endpoint, route, deadline, policy):
        assert endpoint.host == "127.0.0.1" and route == "/metrics"
        assert policy.metrics_body_bytes == 327680
        ports.append(endpoint.port)
        bounds.append(deadline)
        return f"{gate.INPUT_SLOTS_METRIC} {next(slots)}\n".encode(), None

    monkeypatch.setattr(gate.probe, "_fetch", fetch)
    monkeypatch.setattr(gate.time, "sleep", lambda _: None)
    net.wait_for_input_slots(options(metrics_body_bytes=327680), time.monotonic() + 5)
    assert ports == list(range(17000, 17004)) * 2
    assert len(set(bounds)) == 1


@pytest.mark.parametrize("last", ["0", "12", "bad", "11\nsumeragi_global_work_input_slots 11"])
def test_capacity_readiness_rejects_inconsistent_slots(tmp_path, monkeypatch, last):
    net = gate.GateNetwork(tmp_path, {}, 4, 1, 17000, 18000)
    reads = []

    def fetch(endpoint, *_):
        reads.append(endpoint.port)
        slots = last if endpoint.port == 17003 else "11"
        return f"{gate.INPUT_SLOTS_METRIC} {slots}\n".encode(), None

    monkeypatch.setattr(gate.probe, "_fetch", fetch)
    monkeypatch.setattr(gate.time, "sleep", lambda _: None)
    with pytest.raises(gate.GateError, match="input slots"):
        net.wait_for_input_slots(options(), time.monotonic() + 5)
    assert len(reads) == 4 * (gate.probe.MAX_METRICS_ATTEMPTS if last == "0" else 1)


def test_capacity_readiness_cannot_extend_startup_or_accept_a_late_round(tmp_path, monkeypatch):
    net = gate.GateNetwork(tmp_path, {}, 4, 1, 17000, 18000)
    clock = [0.0]
    monkeypatch.setattr(gate.time, "monotonic", lambda: clock[0])
    monkeypatch.setattr(gate.time, "monotonic_ns", lambda: int(clock[0] * NS))

    def fetch(endpoint, *_):
        clock[0] += 1.0
        return f"{gate.INPUT_SLOTS_METRIC} 11\n".encode(), None

    monkeypatch.setattr(gate.probe, "_fetch", fetch)
    with pytest.raises(gate.GateError, match="input slots"):
        net.wait_for_input_slots(options(), 4.0)
    assert clock[0] == 4.0
    with pytest.raises(gate.GateError, match="input slots"):
        net.wait_for_input_slots(options(), 4.0)
    assert clock[0] == 4.0


def test_lane_activation_does_not_accept_late_readiness_or_submit_after_expiry(monkeypatch):
    clock = [0.0]
    monkeypatch.setattr(gate.time, "monotonic", lambda: clock[0])
    net = gate.GateNetwork.__new__(gate.GateNetwork)
    pings = []

    def late_lanes(*, deadline):
        assert deadline == 5.0
        clock[0] = deadline
        return lanes_snapshot({1: 0, 2: 0, 3: 0})

    monkeypatch.setattr(net, "lanes", late_lanes)
    monkeypatch.setattr(net, "advance_global_chain", lambda *args: pings.append(args))
    with pytest.raises(gate.GateError, match="after 0 pings"):
        net.wait_for_lane_instances(4, timeout_s=5)
    assert not pings


def test_lane_activation_ping_uses_only_remaining_deadline(monkeypatch):
    clock = [0.0]
    monkeypatch.setattr(gate.time, "monotonic", lambda: clock[0])
    net = gate.GateNetwork.__new__(gate.GateNetwork)

    def lanes(*, deadline):
        clock[0] = 3.0
        return lanes_snapshot({1: 0, 2: 0}, halted=True)

    def ping(message, timeout_s):
        assert message == "scaling-lane-activation-0"
        assert timeout_s == 2.0
        clock[0] += timeout_s

    monkeypatch.setattr(net, "lanes", lanes)
    monkeypatch.setattr(net, "advance_global_chain", ping)
    with pytest.raises(gate.GateError, match="after 1 pings"):
        net.wait_for_lane_instances(4, timeout_s=5)


def test_lane_snapshot_stops_dispatching_reads_when_deadline_expires(monkeypatch):
    clock = [0.0]
    monkeypatch.setattr(gate.time, "monotonic", lambda: clock[0])
    net = gate.GateNetwork.__new__(gate.GateNetwork)
    net.validators = 4
    monkeypatch.setattr(net, "node", lambda index: f"peer{index}")
    monkeypatch.setattr(net, "api_port", lambda index: 9000 + index)
    reads = []

    def read(index, command, timeout):
        reads.append((index, command, timeout))
        clock[0] += timeout
        return []

    monkeypatch.setattr(net, "consensus_read", read)
    assert net.lanes(deadline=2.0) == {"peer0": [], "peer1": None, "peer2": None, "peer3": None}
    assert reads == [(0, "lanes", 2.0)]


def test_consensus_snapshots_use_the_generated_operator_and_each_original_endpoint(tmp_path, monkeypatch):
    net = gate.GateNetwork(tmp_path, {}, 4, 1, 17000, 18000)
    monkeypatch.setattr(net, "client_config", lambda index: tmp_path / f"client{index}.toml")
    reads = []

    def cli(config, arguments, timeout):
        assert arguments[:-1] == [
            "--operator-private-key-file", str(net.net_dir / "runtime/operator-signer.key"),
            "--output-format", "json", "ops", "sumeragi",
        ]
        assert timeout == 3.0
        reads.append((config, arguments[-1]))
        return "[]" if arguments[-1] == "lanes" else '{"committed_height": 5}'

    monkeypatch.setattr(net, "cli", cli)
    assert net.lanes() == {f"peer{i}": [] for i in range(4)}
    assert net.statuses() == {f"peer{i}": {"committed_height": 5} for i in range(4)}
    assert reads == [(tmp_path / f"client{i}.toml", name) for name in ("lanes", "status") for i in range(4)]


@pytest.mark.parametrize("cpus, workers", [(None, 1), (3, 1), (8, 2), (20, 5), (31, 7), (64, 8)])
def test_validator_workers_are_shared_once_for_the_whole_plan(monkeypatch, cpus, workers):
    monkeypatch.setattr(gate.os, "cpu_count", lambda: cpus)
    plan = gate.resolve_options(gate.build_parser().parse_args([]))
    assert plan.validator_workers == workers
    record = gate.plan_record(plan, {}, {}, gate.evidence_budget(plan, gate.worker_static_files()))
    monkeypatch.setattr(gate.os, "cpu_count", lambda: 12)
    assert gate.options_from_plan(record).validator_workers == workers


@pytest.mark.parametrize("workers", [True, 0, 9, 5.0, None])
def test_invalid_validator_workers_are_rejected(workers):
    with pytest.raises(ValueError, match="validator worker"):
        gate.validate_options(options(validator_workers=workers))


def test_gate_listens_only_on_probed_loopback_ports_with_original_handshake(tmp_path):
    net = gate.GateNetwork(tmp_path, {}, 4, 1, 17000, 18000)
    net.net_dir.mkdir()
    for index in range(net.validators):
        net.config(index).write_text(
            f'[network]\naddress = "{gate.soak.addr_literal("0.0.0.0", 18000 + index)}"\n'
            '[network.soranet_handshake.pow]\ndifficulty = 7\n'
            f'[torii]\naddress = "{gate.soak.addr_literal("0.0.0.0", 17000 + index)}"\n'
        )
    net.configure_validators(options(storage_budget_mb=1))
    for index in range(net.validators):
        config = net.config(index).read_text()
        for section, port in (("network", 18000), ("torii", 17000)):
            assert gate.soak.toml_string_value(config, section, "address") == gate.soak.addr_literal(
                "127.0.0.1", port + index
            )
        assert '[network.soranet_handshake.pow]\ndifficulty = 7' in config
        assert f"local_budget_bytes = {gate.MIB}" in config
        for key in ("scheduler_min_threads", "scheduler_max_threads", "rayon_global_threads", "workers"):
            assert f"{key} = 5" in config


def test_failed_operator_read_never_echoes_signing_inputs(tmp_path, monkeypatch):
    net = gate.GateNetwork(tmp_path, {"iroha": Path("iroha")}, 4, 1, 17000, 18000)
    failure = gate.subprocess.CompletedProcess([], 1, "input-marker", "credential-marker")
    monkeypatch.setattr(gate.subprocess, "run", lambda *args, **kwargs: failure)
    with pytest.raises(gate.GateError) as error:
        net.cli(tmp_path / "client.toml", ["--operator-private-key-file", "path-marker"])
    assert "marker" not in str(error.value)


def test_load_accounts_pass_the_seed_in_an_owner_only_file_and_remove_it(tmp_path, monkeypatch):
    net = gate.GateNetwork(tmp_path, {"kagami": Path("kagami")}, 4, 1, 17000, 18000)
    network_id = tmp_path / "network_id"
    network_id.write_text("fixture-network\n")
    client = tmp_path / "client.toml"
    client.write_text(
        f'chain = "fixture-chain"\nnetwork_id_file = {json.dumps(str(network_id))}\n'
        "\n[account]\nchain_discriminant = 753\n"
    )
    monkeypatch.setattr(gate.GateNetwork, "client_config", lambda self, index: client)
    seed_hex = hashlib.sha256(b"scaling-accounts:pair-secret").hexdigest()
    seen = {}

    def run(command, **kwargs):
        seed_file = Path(command[command.index("--seed-file") + 1])
        seen.update(command=command, path=seed_file, mode=seed_file.stat().st_mode & 0o777, text=seed_file.read_text())
        return gate.subprocess.CompletedProcess(command, 1, "", "")

    monkeypatch.setattr(gate.subprocess, "run", run)
    with pytest.raises(gate.GateError):
        net.load_accounts(2, "pair-secret")
    assert seen["path"].is_absolute() and seen["path"].parent == tmp_path
    assert seen["mode"] == 0o600 and seen["text"] == seed_hex + "\n"
    assert "--seed-hex" not in seen["command"] and seed_hex not in seen["command"]
    assert not seen["path"].exists()


def test_run_requires_capacity_before_funding_within_the_original_startup(tmp_path, monkeypatch):
    plan = options()
    ledger = gate.evidence_budget(plan, gate.worker_static_files())
    monkeypatch.setattr(gate.soak, "port_free", lambda _: True)
    for method in ("generate", "configure_validators", "start"):
        monkeypatch.setattr(gate.GateNetwork, method, lambda *args: None)
    clock = [12.0]
    monkeypatch.setattr(gate.time, "monotonic", lambda: clock[0])

    def ready(net, timeout_s, max_restarts):
        assert timeout_s == 300 and max_restarts == 0
        clock[0] += 180

    def capacity(net, options, deadline):
        assert options is plan and deadline - clock[0] == 120
        raise gate.GateError("capacity unavailable")

    monkeypatch.setattr(gate.soak, "wait_for_torii", ready)
    monkeypatch.setattr(gate.GateNetwork, "wait_for_input_slots", capacity)
    monkeypatch.setattr(gate.GateNetwork, "load_accounts", lambda *args: pytest.fail("premature funding"))
    record = gate.run_one(tmp_path, plan, {}, tmp_path / "iroha3d", "0" * 64, ledger, 0, 1, "one_lane", "fixture")
    assert record["status"] == "failed" and record["failure"] == "capacity unavailable"
    assert record["global_ceiling"]["input_slots"] is None


def test_run_does_not_hide_startup_retries_or_publish_timed_out_arguments(tmp_path, monkeypatch):
    plan = options()
    ledger = gate.evidence_budget(plan, gate.worker_static_files())
    monkeypatch.setattr(gate.soak, "port_free", lambda _: True)
    for method in ("generate", "configure_validators", "start"):
        monkeypatch.setattr(gate.GateNetwork, method, lambda *args: None)

    def wait(net, timeout_s, max_restarts):
        assert max_restarts == 0
        raise gate.subprocess.TimeoutExpired(["kagami", "--seed-hex", "sensitive-marker"], timeout_s)

    monkeypatch.setattr(gate.soak, "wait_for_torii", wait)
    record = gate.run_one(tmp_path, plan, {}, tmp_path / "iroha3d", "0" * 64, ledger, 0, 1, "one_lane", "fixture")
    assert record["status"] == "failed" and "TimeoutExpired" in record["failure"]
    assert "sensitive-marker" not in (gate.run_directory(tmp_path, 1, "one_lane") / "run.json").read_text()


@pytest.mark.parametrize("keep_state", [False, True])
def test_gate_separates_private_pair_material_from_workload_and_evidence(tmp_path, monkeypatch, keep_state):
    out = tmp_path / "evidence"
    scratch = tmp_path / "private"
    scratch.mkdir()
    monkeypatch.setattr(gate.tempfile, "tempdir", str(scratch))
    monkeypatch.setattr(gate.soak, "port_free", lambda _: True)
    stub = tmp_path / "executable"
    stub.write_bytes(b"test file only")
    monkeypatch.setattr(gate.soak, "resolve_bins", lambda _: {"iroha3d": stub})
    seeds = []
    roots = []

    def generate(net):
        seeds.append(net.seed)
        roots.append(net.run_dir)
        assert net.run_dir.parent == scratch.resolve()
        assert net.run_dir.stat().st_mode & 0o777 == 0o700
        gate.write_private(net.net_dir / "credential", "credential-marker")
        gate.write_private(net.state_dir(0) / "block", "retained-state")
        raise RuntimeError(f"raw child error with credential-marker {net.seed}")

    monkeypatch.setattr(gate.GateNetwork, "generate", generate)
    args = ["--out", str(out), "--pairs", "2", "--seed-namespace", "public"]
    assert gate.main(args + (["--keep-state"] if keep_state else [])) == gate.EXIT_FAIL
    assert len(seeds) == 4 and seeds[0] == seeds[1] != seeds[2] == seeds[3]
    assert len(set(roots)) == 4 and not any(root.exists() for root in roots)
    assert len(list(scratch.iterdir())) == (4 if keep_state else 0)
    for pair, variant in gate.run_order(2):
        run = json.loads((gate.run_directory(out, pair, variant) / "run.json").read_text())
        assert run["seed"] == gate.pair_seed("public", pair)
        assert run["status"] == "failed"
        if keep_state:
            state = Path(run["state_directory"])
            assert state.parent == scratch.resolve()
            assert state.stat().st_mode & 0o777 == 0o700
            assert (state / "peer0" / "block").read_text() == "retained-state"
        else:
            assert "state_directory" not in run
    report = b"".join(path.read_bytes() for path in out.rglob("*") if path.is_file())
    assert b"credential-marker" not in report and b"retained-state" not in report
    assert all(seed.encode() not in report for seed in seeds)


# A gate process whose first run has written private files and then waits, as a run waits for
# its load. Arguments: the gate script, the report directory, the directory private files are
# created in, and how long stopping the validators takes.
TERMINATED_GATE = """
import importlib.util
import sys
import time
from pathlib import Path

script, out, scratch, stop_seconds = sys.argv[1:5]
spec = importlib.util.spec_from_file_location("sumeragi_scaling_gate_terminated", script)
gate = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = gate
spec.loader.exec_module(gate)
gate.tempfile.tempdir = scratch
gate.soak.port_free = lambda _: True
gate.soak.resolve_bins = lambda _: {"iroha3d": Path(scratch).parent / "executable"}


def generate(net):
    gate.write_private(net.net_dir / "credential", "credential-marker")
    gate.write_private(net.run_dir / "accounts.seed", "seed-marker")
    print(f"ready {net.run_dir}", flush=True)
    time.sleep(120)


def stop_all(net):
    print("stopping", flush=True)
    time.sleep(float(stop_seconds))
    print("stopped", flush=True)


gate.GateNetwork.generate = generate
gate.GateNetwork.stop_all = stop_all
sys.exit(gate.main(["--out", out, "--pairs", "2", "--seed-namespace", "public"]))
"""


def line_after(child, prefix):
    """The rest of the gate's next output line that starts with ``prefix``."""
    for line in child.stdout:
        if line.startswith(prefix):
            return line[len(prefix) :].strip()
    pytest.fail(f"the gate ended before printing {prefix!r}")


def terminated_gate(tmp_path, stop_seconds, signals):
    """Run ``TERMINATED_GATE`` and send it ``signals``: the first while its run waits, every
    later one while its cleanup stops the validators. Returns the exit status, the runtime
    directory of the interrupted run and the output that followed the first signal."""
    scratch = tmp_path / "private"
    scratch.mkdir()
    (tmp_path / "executable").write_bytes(b"test file only")
    command = [sys.executable, "-B", "-c", TERMINATED_GATE, str(SCRIPT), str(tmp_path / "evidence"), str(scratch)]
    child = subprocess.Popen(command + [str(stop_seconds)], stdout=subprocess.PIPE, text=True)
    try:
        runtime = Path(line_after(child, "ready "))
        assert (runtime / "accounts.seed").read_text() == "seed-marker"
        child.send_signal(signals[0])
        if signals[1:]:
            line_after(child, "stopping")
            for later in signals[1:]:
                child.send_signal(later)
        rest = child.stdout.read()
        return child.wait(timeout=60), runtime, rest
    finally:
        child.kill()
        child.wait()
        child.stdout.close()


@pytest.mark.parametrize("signum", gate.Termination.SIGNALS)
def test_terminated_gate_removes_its_private_files_and_reports_the_signal(tmp_path, signum):
    status, runtime, _ = terminated_gate(tmp_path, 0, [signum])
    assert status == 128 + signum
    assert not runtime.exists() and list((tmp_path / "private").iterdir()) == []
    left = b"".join(path.read_bytes() for path in tmp_path.rglob("*") if path.is_file())
    assert b"credential-marker" not in left and b"seed-marker" not in left
    # The interrupted run is not recorded, no second run starts and no verdict is written.
    assert not list((tmp_path / "evidence").rglob("run.json"))
    assert not (tmp_path / "evidence" / "verdict.json").exists()
    assert len(list((tmp_path / "evidence" / "runs").iterdir())) == 1


@pytest.mark.parametrize("signum", gate.Termination.SIGNALS)
def test_later_termination_signals_do_not_interrupt_the_cleanup(tmp_path, signum):
    status, runtime, rest = terminated_gate(tmp_path, 1, [signum, *gate.Termination.SIGNALS])
    assert status == 128 + signum
    assert "stopped" in rest
    assert not runtime.exists() and list((tmp_path / "private").iterdir()) == []


@pytest.fixture
def termination_signals():
    """Handlers that fail the test, in place of the default action that would end pytest,
    when a termination signal arrives outside the gate's own handler."""

    def unexpected(signum, _frame):
        raise AssertionError(f"signal {signum} was not handled by the gate")

    previous = {signum: signal.signal(signum, unexpected) for signum in gate.Termination.SIGNALS}
    yield unexpected
    for signum, handler in previous.items():
        signal.signal(signum, handler)


def signal_this_process(signum):
    """Deliver ``signum`` to this process and wait for a handler that raises."""
    os.kill(os.getpid(), signum)
    time.sleep(30)


@pytest.mark.parametrize("signum", gate.Termination.SIGNALS)
def test_first_termination_signal_exits_and_the_handlers_are_restored(termination_signals, signum):
    cleaned = False
    with pytest.raises(SystemExit) as exit_:
        with gate.Termination() as termination:
            assert all(signal.getsignal(each) != termination_signals for each in gate.Termination.SIGNALS)
            try:
                signal_this_process(signum)
            finally:
                # The cleanup of the run: no further termination signal may raise inside it.
                for later in gate.Termination.SIGNALS:
                    os.kill(os.getpid(), later)
                time.sleep(0.05)
                cleaned = True
    assert exit_.value.code == 128 + signum and termination.signum == signum and cleaned
    assert all(signal.getsignal(each) == termination_signals for each in gate.Termination.SIGNALS)


def test_a_termination_signal_ignored_on_entry_stays_ignored(termination_signals):
    ignored, handled = gate.Termination.SIGNALS[-1], gate.Termination.SIGNALS[0]
    signal.signal(ignored, signal.SIG_IGN)
    with gate.Termination() as termination:
        assert signal.getsignal(ignored) == signal.SIG_IGN
        os.kill(os.getpid(), ignored)
        time.sleep(0.05)
        assert termination.signum is None
        if handled != ignored:
            assert signal.getsignal(handled) not in (termination_signals, signal.SIG_IGN, signal.SIG_DFL)
    assert signal.getsignal(ignored) == signal.SIG_IGN


def test_protected_directory_is_removed_at_exit_only_after_a_termination_signal(tmp_path, termination_signals):
    runtime, released, untouched = (tmp_path / name for name in ("runtime", "released", "untouched"))
    for directory in (runtime, released, untouched):
        gate.write_private(directory / "net" / "key", "credential-marker")
    with gate.Termination() as termination:
        termination.protect(untouched)
    assert (untouched / "net" / "key").is_file()
    with pytest.raises(SystemExit):
        with gate.Termination() as termination:
            termination.protect(runtime)
            termination.protect(released)
            termination.release(released)
            signal_this_process(signal.SIGTERM)
    assert not runtime.exists()
    assert (released / "net" / "key").is_file() and (untouched / "net" / "key").is_file()


def test_runtime_directory_is_removed_when_the_signal_interrupts_its_removal(tmp_path, monkeypatch, termination_signals):
    out = tmp_path / "evidence"
    scratch = tmp_path / "private"
    scratch.mkdir()
    monkeypatch.setattr(gate.tempfile, "tempdir", str(scratch))
    monkeypatch.setattr(gate.soak, "port_free", lambda _: True)
    stub = tmp_path / "executable"
    stub.write_bytes(b"test file only")
    monkeypatch.setattr(gate.soak, "resolve_bins", lambda _: {"iroha3d": stub})

    def generate(net):
        gate.write_private(net.net_dir / "credential", "credential-marker")
        raise RuntimeError("the run fails and removes its runtime directory")

    monkeypatch.setattr(gate.GateNetwork, "generate", generate)
    remove = gate.shutil.rmtree
    removals = []

    def rmtree(path, *args, **kwargs):
        removals.append(path)
        if len(removals) == 1:
            signal_this_process(signal.SIGTERM)
        remove(path, *args, **kwargs)

    monkeypatch.setattr(gate.shutil, "rmtree", rmtree)
    with pytest.raises(SystemExit) as exit_:
        gate.main(["--out", str(out), "--pairs", "2", "--seed-namespace", "public"])
    assert exit_.value.code == 128 + signal.SIGTERM
    assert len(removals) == 2 and removals[0] == removals[1] and removals[0].parent == scratch.resolve()
    assert list(scratch.iterdir()) == []


def test_no_run_starts_after_a_termination_signal_when_the_cleanup_fails(tmp_path, monkeypatch, termination_signals):
    stub = tmp_path / "executable"
    stub.write_bytes(b"test file only")
    monkeypatch.setattr(gate.soak, "resolve_bins", lambda _: {"iroha3d": stub})
    runs = []

    def run_one(*args):
        runs.append(args)
        try:
            signal_this_process(signal.SIGTERM)
        finally:
            raise gate.GateError("the cleanup failed")

    monkeypatch.setattr(gate, "run_one", run_one)
    with pytest.raises(SystemExit) as exit_:
        gate.main(["--out", str(tmp_path / "evidence"), "--pairs", "2", "--seed-namespace", "public"])
    assert exit_.value.code == 128 + signal.SIGTERM
    assert len(runs) == 1
    assert not (tmp_path / "evidence" / "verdict.json").exists()
    assert signal.getsignal(signal.SIGTERM) == termination_signals


def test_lane_readiness_rejects_malformed_record():
    snapshot = lanes_snapshot({1: 0, 2: 0, 3: 0})
    snapshot["peer0"][0]["record"] = "invalid"
    assert not gate.lane_instances_running(snapshot, 4)


def test_one_lane_run_has_no_lane_records():
    assert gate.lanes_used("one_lane", {f"peer{i}": [] for i in range(4)}, {f"peer{i}": [] for i in range(4)}, {}) == (True, [])
    used, _ = gate.lanes_used("one_lane", {}, lanes_snapshot({1: 3}), {})
    assert not used


def test_lane_frontier_is_the_lowest_merged_height_over_validators():
    snapshot = lanes_snapshot({1: 5})
    snapshot["peer2"][0]["record"]["merged"]["height"] = 3
    snapshot["peer1"] = None
    frontier = gate.lane_frontiers(snapshot)
    assert frontier["1"]["merged_height"] == 3
    assert frontier["1"]["peers"] == ["peer0", "peer2", "peer3"]


# ---------------------------------------------------------------------------------------------
# Lane policy
# ---------------------------------------------------------------------------------------------


def test_gate_reads_transaction_topologies_and_preserves_validator_proofs(tmp_path):
    net = gate.GateNetwork(tmp_path, {}, 4, 1, 17000, 18000)
    net.net_dir.mkdir()
    entries = [
        {"peer": "ea0130" + f"{i:02X}" * 48, "pop_hex": prefix + f"{i:02x}" * 96}
        for i, prefix in zip([12, 11, 10, 13], ["", "0x", "0X", ""])
    ]
    transactions = [{}, {"topology": entries[:1]}, {"topology": []}, {"topology": entries[1:]}]
    (net.net_dir / "genesis.json").write_text(json.dumps({"transactions": transactions}))
    members = net.validator_members()
    assert [member["peer"] for member in members] == [entry["peer"] for entry in entries]
    policy = gate.lane_policy({}, {}, members, ["a", "b", "c", "d"], 4)
    for lane in policy["fixed"]:
        assert [base64.b64decode(m["pop"]) for m in lane["committee"]] == [
            bytes([i]) * 96 for i in range(10, 14)
        ]


@pytest.mark.parametrize("failure", [
    "root_only", "bad_transaction", "bad_topology", "bad_member", "short", "duplicate",
    "missing_key", "missing_proof", "wrong_algorithm", "bad_hex", "short_proof",
])
def test_gate_rejects_invalid_genesis_rosters(tmp_path, failure):
    net = gate.GateNetwork(tmp_path, {}, 4, 1, 17000, 18000)
    net.net_dir.mkdir()
    entries = [{"peer": "ea0130" + f"{i:02X}" * 48, "pop_hex": "12" * 96} for i in range(4)]
    genesis = {"transactions": [{"topology": entries}]}
    if failure == "root_only":
        genesis = {"topology": entries}
    elif failure == "bad_transaction":
        genesis["transactions"].append(None)
    elif failure == "bad_topology":
        genesis["transactions"].append({"topology": {}})
    elif failure == "bad_member":
        entries[-1] = None
    elif failure == "short":
        entries.pop()
    elif failure == "duplicate":
        entries[-1]["peer"] = entries[0]["peer"].upper()
    elif failure == "missing_key":
        del entries[-1]["peer"]
    elif failure == "missing_proof":
        del entries[-1]["pop_hex"]
    elif failure == "wrong_algorithm":
        entries[-1]["peer"] = "ed0120" + "01" * 32
    elif failure == "bad_hex":
        entries[-1]["pop_hex"] = "zz" * 96
    elif failure == "short_proof":
        entries[-1]["pop_hex"] = "ab"
    (net.net_dir / "genesis.json").write_text(json.dumps(genesis))
    with pytest.raises(gate.GateError):
        net.validator_members()


def test_policy_authors_sorted_peer_proof_pairs_without_mutating_the_topology():
    members = [{"peer": f"bls{index}", "pop": f"pop{index}"} for index in (1, 3, 0, 2)]
    ids = [f"load{index}" for index in range(4)]
    policy = gate.lane_policy({}, {}, members, ids, 4)
    expected = sorted(members, key=lambda member: member["peer"])
    assert all(lane["committee"] == expected for lane in policy["fixed"])
    assert members[0]["peer"] == "bls1"
    with pytest.raises(ValueError, match="distinct"):
        gate.lane_policy({}, {}, members[:3] + [members[1]], ids, 4)


def test_lane_policy_routes_each_account_to_its_lane_with_the_whole_committee():
    members = [{"peer": f"bls{index}", "pop": f"cG9w{index}"} for index in range(4)]
    accounts = [f"account{index}" for index in range(8)]
    policy = gate.lane_policy({"block_time_ms": 1000}, {"data_shards": 4}, members, accounts, 4)
    assert [lane["lane"] for lane in policy["fixed"]] == [1, 2, 3]
    assert all(lane["committee"] == members and lane["dataspace"] == 0 for lane in policy["fixed"])
    assert policy["routes"] == [
        {"lane": index % 4, "account": f"account{index}", "instruction": None}
        for index in range(8)
        if index % 4
    ]
    assert (policy["anchor_freshness"], policy["max_merge_blocks"], policy["stall_window"]) == (16, 16, 64)
    assert policy["autoscale"] is None
    assert policy["lane_params"] == {"block_time_ms": 1000}
    assert gate.lane_policy_parameter(policy) == {"Custom": {"id": "sumeragi_lane_policy", "payload": policy}}
    with pytest.raises(ValueError):
        gate.lane_policy({}, {}, members, accounts[:6], 4)
    with pytest.raises(ValueError):
        gate.lane_policy({}, {}, [], accounts, 4)


def test_account_lanes_split_the_workload_evenly():
    lanes = [gate.lane_of_account(index, 4) for index in range(8)]
    assert sorted(lanes) == [0, 0, 1, 1, 2, 2, 3, 3]
    assert {gate.lane_of_account(index, 1) for index in range(8)} == {0}


def test_generated_accounts_inherit_the_localnet_account_network_context():
    client = (
        'chain = "c"\nchain_discriminant = 1\n\n[transaction]\nnonce = false\n\n'
        '[account]\nchain_discriminant = 753  # node default\nprivate_key = "secret"\n'
        'public_key  = "ed0120AB"\n\n[basic_auth]\nweb_login = "w"\n'
    )
    assert gate.account_network_context(client) == "chain_discriminant = 753\n"
    profiled = '[account]\nprofile = "taira"\nchain_discriminant = 369\n'
    assert gate.account_network_context(profiled) == 'profile = "taira"\nchain_discriminant = 369\n'
    for missing in ('chain_discriminant = 753\n[account]\npublic_key = "k"\n', ""):
        with pytest.raises(gate.GateError):
            gate.account_network_context(missing)


# ---------------------------------------------------------------------------------------------
# Verdict
# ---------------------------------------------------------------------------------------------


# Ten input slots per 1 s block: a global ceiling of 10 tx/s, below the offered 20 tx/s.
CEILING = (10, 1000)
OFFERED = Fraction(20)


def run_record(pair, variant, *, status="complete", complete=True, used=True, maxima=None, ceiling=CEILING):
    return {
        "pair_index": pair,
        "variant": variant,
        "status": status,
        "failure": None if status == "complete" else "transaction load failed (1)",
        "resources": {"complete": complete, "maxima": maxima or {"rss_bytes_sum": 1000 * pair}},
        "lanes": {"used": used, "problems": [] if used else ["lane 2 merged no new block"]},
        "node_counters": None,
        "global_ceiling": {"input_slots": ceiling[0], "block_cadence_ms": ceiling[1]},
    }


def measurement(pair, variant, throughput, latencies, requests=None):
    return gate.RunMeasurement(
        pair_index=pair,
        variant=variant,
        warmup_requests=16,
        measurement_requests=requests if requests is not None else len(latencies),
        committed_in_window=0,
        drain_committed=0,
        throughput_tps=Fraction(throughput),
        p95_latency_ns=gate.p95_nearest_rank(latencies),
        max_latency_ns=max(latencies),
        latencies_ns=tuple(latencies),
        first_height=1,
        last_height=2,
    )


def experiment(one_tps, four_tps, one_latency, four_latency, pairs=5):
    runs, measured = [], {}
    for pair in range(1, pairs + 1):
        for variant, tps, latency in (("one_lane", one_tps, one_latency), ("four_lane", four_tps, four_latency)):
            runs.append(run_record(pair, variant))
            measured[(pair, variant)] = measurement(pair, variant, tps[pair - 1], [latency] * 100)
    return runs, measured


def test_passing_experiment_meets_every_threshold_and_qualifies():
    runs, measured = experiment([10, 11, 10, 9, 10], [9, Fraction(19, 2), 10, 11, 10], NS, NS)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["ok"] is True and verdict["release_qualifying"] is True
    assert verdict["failures"] == []
    assert verdict["one_lane"]["median_throughput_tps"]["exact"] == "10/1"
    assert verdict["four_lane"]["median_throughput_tps"]["exact"] == "10/1"
    assert verdict["global_ceiling_tps"]["exact"] == "10/1"
    assert verdict["offered_load_tps"]["exact"] == "20/1"
    assert verdict["throughput_ratio"]["exact"] == "1/1"
    assert verdict["p95_latency_ratio"]["exact"] == "1/1"
    assert verdict["criteria"] == {"runs_complete": True, "throughput": True, "latency": True, "ceiling": True}
    assert verdict["one_lane"]["resource_maxima"] == {"rss_bytes_sum": 5000}
    assert [run["pair_index"] for run in verdict["runs"]] == [1, 1, 2, 2, 3, 3, 4, 4, 5, 5]
    json.dumps(verdict)


def test_exact_threshold_boundaries_pass_and_just_below_fails():
    runs, measured = experiment([10] * 5, [9] * 5, 4 * NS, 5 * NS)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["throughput_ratio"]["exact"] == "9/10" and verdict["p95_latency_ratio"]["exact"] == "5/4"
    assert verdict["ok"] is True
    runs, measured = experiment([10] * 5, [9] * 4 + [Fraction(899, 100)], 4 * NS, 5 * NS)
    # The median ignores one slow four-lane run.
    assert gate.evaluate(runs, measured, 5, 100, OFFERED)["ok"] is True
    runs, measured = experiment([10] * 5, [Fraction(899, 100)] * 5, 4 * NS, 5 * NS)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["ok"] is False and verdict["criteria"]["throughput"] is False
    assert any("throughput ratio" in item for item in verdict["failures"])
    runs, measured = experiment([10] * 5, [9] * 5, 4 * NS, 5 * NS + 1)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["ok"] is False and verdict["criteria"]["latency"] is False
    assert any("p95 latency ratio" in item for item in verdict["failures"])


def test_pooled_p95_spans_every_run_of_a_variant():
    runs, measured = experiment([10] * 5, [10] * 5, NS, NS)
    # One four-lane run with a slow tail moves the pooled p95 of 500 samples: 25 slow samples
    # sit exactly at rank 476 and above, so the 475th value (p95) stays fast.
    measured[(3, "four_lane")] = measurement(3, "four_lane", 10, [NS] * 75 + [9 * NS] * 25)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["four_lane"]["pooled_p95_latency_ms"] == 1000.0 and verdict["ok"] is True
    measured[(3, "four_lane")] = measurement(3, "four_lane", 10, [NS] * 74 + [9 * NS] * 26)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["four_lane"]["pooled_p95_latency_ms"] == 9000.0
    assert verdict["ok"] is False


def test_incomplete_or_partial_experiments_do_not_pass():
    runs, measured = experiment([10] * 5, [10] * 5, NS, NS)
    runs[3] = run_record(2, "four_lane", status="failed")
    del measured[(2, "four_lane")]
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["ok"] is False and verdict["throughput_ratio"] is None
    assert verdict["criteria"]["runs_complete"] is False
    assert any("pair 2 four_lane" in item for item in verdict["failures"])

    runs, measured = experiment([10] * 5, [10] * 5, NS, NS)
    runs[1] = run_record(1, "four_lane", used=False)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["ok"] is False and any("lane 2" in item for item in verdict["failures"])

    runs, measured = experiment([10] * 5, [10] * 5, NS, NS)
    runs[0] = run_record(1, "one_lane", complete=False)
    assert gate.evaluate(runs, measured, 5, 100, OFFERED)["ok"] is False

    runs, measured = experiment([10] * 5, [10] * 5, NS, NS)
    measured[(4, "one_lane")] = measurement(4, "one_lane", 10, [NS] * 99)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["ok"] is False and any("99 latency samples" in item for item in verdict["failures"])

    runs, measured = experiment([10] * 5, [10] * 5, NS, NS)
    verdict = gate.evaluate(runs[:-2], {k: v for k, v in measured.items() if k[0] < 5}, 5, 100, OFFERED)
    assert verdict["ok"] is False and "pair 5 four_lane: not run" in verdict["failures"]


def test_one_pair_verdict_is_partial_and_never_release_qualifying():
    runs, measured = experiment([10], [10], NS, NS, pairs=1)
    verdict = gate.evaluate(runs, measured, 1, 100, OFFERED)
    assert verdict["ok"] is True and verdict["release_qualifying"] is False


def test_a_lowered_latency_sample_minimum_never_qualifies():
    runs, measured = experiment([10] * 5, [10] * 5, NS, NS)
    verdict = gate.evaluate(runs, measured, 5, 50, OFFERED)
    assert verdict["ok"] is True and verdict["release_qualifying"] is False


def test_each_variant_must_reach_the_global_ceiling():
    runs, measured = experiment([Fraction(89, 10)] * 5, [Fraction(89, 10)] * 5, NS, NS)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["throughput_ratio"]["exact"] == "1/1" and verdict["criteria"]["throughput"] is True
    assert verdict["ok"] is False and verdict["criteria"]["ceiling"] is False
    assert any("one_lane median throughput 8.900" in item for item in verdict["failures"])
    assert any("four_lane median throughput 8.900" in item for item in verdict["failures"])
    # Exactly a tenth above or below the ceiling still passes; more than that fails.
    for tps, ok in ((9, True), (11, True), (Fraction(111, 10), False)):
        runs, measured = experiment([tps] * 5, [tps] * 5, NS, NS)
        assert gate.evaluate(runs, measured, 5, 100, OFFERED)["ok"] is ok, tps


def test_the_offered_load_must_reach_one_observed_global_ceiling():
    runs, measured = experiment([10] * 5, [10] * 5, NS, NS)
    assert gate.evaluate(runs, measured, 5, 100, Fraction(10))["ok"] is True
    for offered in (Fraction(999, 100), None):
        verdict = gate.evaluate(runs, measured, 5, 100, offered)
        assert verdict["ok"] is False and verdict["criteria"]["ceiling"] is False
        assert any("does not reach the global ceiling" in item for item in verdict["failures"])
    runs[3] = run_record(2, "four_lane", ceiling=(11, 1000))
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["ok"] is False and verdict["global_ceiling_tps"] is None
    assert "runs report different global ceilings" in verdict["failures"]
    runs[3] = run_record(2, "four_lane", ceiling=(None, 1000))
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["ok"] is False and "global ceiling not observed in every run" in verdict["failures"]


def test_global_ceiling_is_input_slots_per_block_cadence():
    assert gate.global_ceiling(11, 1000) == 11
    assert gate.global_ceiling(11, 2000) == Fraction(11, 2)
    for slots, cadence in ((0, 1000), (11, 0), (None, 1000), (11, "1000"), (True, 1000)):
        assert gate.global_ceiling(slots, cadence) is None


def test_input_slots_come_from_every_validator_preflight_metrics(tmp_path):
    def capture(bodies):
        peers = []
        for index, body in enumerate(bodies):
            name = f"preflight-0000000000-peer-{index:04}-metrics.body"
            (tmp_path / name).write_text(body)
            peers.append({"peer_id": f"peer{index}", "metrics": {"body": {"name": name}}})
        return [{"kind": "preflight", "sequence": 0, "peers": peers}, {"kind": "sample", "sequence": 1, "peers": []}]

    body = "# TYPE sumeragi_global_work_input_slots gauge\nsumeragi_global_work_input_slots 11\nother 3\n"
    assert gate.preflight_input_slots(tmp_path, capture([body] * 4)) == 11
    assert gate.metric_value("sumeragi_global_work_input_slots_x 4\n", gate.INPUT_SLOTS_METRIC) is None
    assert gate.metric_value("sumeragi_global_work_input_slots 2.5\n", gate.INPUT_SLOTS_METRIC) is None
    disagreeing = [body] * 3 + [body.replace(" 11", " 12")]
    assert gate.preflight_input_slots(tmp_path, capture(disagreeing)) is None
    assert gate.preflight_input_slots(tmp_path, capture([body] * 3 + ["other 3\n"])) is None
    assert gate.preflight_input_slots(tmp_path, capture([body])[1:]) is None


def test_zero_one_lane_throughput_has_no_ratio():
    runs, measured = experiment([0] * 5, [20] * 5, NS, NS)
    verdict = gate.evaluate(runs, measured, 5, 100, OFFERED)
    assert verdict["throughput_ratio"] is None and verdict["ok"] is False


# ---------------------------------------------------------------------------------------------
# --analyze over a finished run directory
# ---------------------------------------------------------------------------------------------


def write_finished_run(out: Path, plan_options, one_latency, four_latency, four_tail=0):
    (out).mkdir(parents=True, exist_ok=True)
    digest = hashlib.sha256(b"fixture iroha3d").hexdigest()
    (out / "plan.json").write_text(json.dumps({
        "schema": gate.PLAN_SCHEMA, "options": dataclasses.asdict(plan_options),
        "binaries": {"iroha3d": {"sha256": digest}},
    }))
    geometry = plan_options.geometry
    timeout = plan_options.resource_timeout_ms * 1_000_000
    lag = plan_options.resource_max_start_lag_ms * 1_000_000
    sampling = {
        "interval_ns": geometry.interval_ns, "response_deadline_ns": timeout,
        "max_start_lag_ns": lag, "first_offset_ns": 0, "final_offset_ns": geometry.final_offset_ns,
        "sample_count": geometry.sample_count,
    }
    for pair, variant in gate.run_order(plan_options.pairs):
        rate = plan_options.rate * (gate.LANES[variant] if plan_options.load_profile == "proportional" else 1)
        warmup = gate.cohort_count(plan_options.warmup_ns, rate)
        requests = gate.cohort_count(plan_options.measurement_ns, rate)
        period = NS * rate.denominator // rate.numerator
        directory = gate.run_directory(out, pair, variant)
        directory.mkdir(parents=True)
        latency = one_latency if variant == "one_lane" else four_latency
        latencies = [latency] * requests
        if variant == "four_lane" and four_tail:
            latencies[-four_tail:] = [plan_options.drain_ns] * four_tail
        trace = synthetic_trace(pair, variant, gate.pair_seed(plan_options.seed_namespace, pair), warmup, latencies, period)
        for index in range(warmup):
            start = -plan_options.warmup_ns - plan_options.drain_ns
            trace["transactions"][index] = trace_row(trace["seed"], "warmup", index + 1, start + index * period, NS)
        (directory / "trace.json").write_text(json.dumps(trace))
        record = run_record(pair, variant)
        record.update(schema=gate.RUN_SCHEMA, seed=trace["seed"], block_cadence_ms=CEILING[1])
        record["lanes_before"] = lanes_snapshot({lane: 0 for lane in range(1, gate.LANES[variant])})
        record["lanes_after"] = lanes_snapshot({lane: 5 for lane in range(1, gate.LANES[variant])})
        record["lanes"]["applied_lane_blocks"] = {str(i): 5 for i in range(1, gate.LANES[variant])}
        captures = directory / "captures"
        captures.mkdir()
        journal = [{
            "event": "plan", "schema": gate.JOURNAL_SCHEMA, "pair_index": pair, "variant": variant,
            "seed": trace["seed"], "workload": "self_owned_account_metadata_insert_v1",
            "accounts": [{"authority": f"load{i}"} for i in range(plan_options.accounts)],
            "account_selection": (
                "(zero_based_cohort_sequence + first8le(sha256(scaling-account-offset-v1:seed))) modulo pool_length"
            ),
            "max_effects_per_account": 1024,
            "local_applied_required": True, "scheduled_requests": warmup + requests,
            "warmup_ns": plan_options.warmup_ns, "measurement_ns": plan_options.measurement_ns,
            "drain_ns": plan_options.drain_ns,
            "submission_lag_bound_ns": int(Fraction(plan_options.max_submission_lag_ms) * 1_000_000),
            "preparation_lookahead": plan_options.preparation_lookahead,
            "preparation_concurrency": plan_options.preparation_concurrency,
            "preparation_ahead_ns": plan_options.preparation_ahead_ms * 1_000_000,
            "max_submissions": plan_options.max_submissions,
            "max_in_flight": plan_options.max_in_flight,
            "max_status_requests": plan_options.max_status_requests,
            "poll_interval_ns": plan_options.poll_interval_ms * 1_000_000,
        }]
        for seq in range(geometry.captures_per_run):
            kind = "sample" if seq else "preflight"
            value = manifest(kind, seq)
            for index, peer in enumerate(value["peers"]):
                identity = {
                    "pid": 110 + index, "uid": 501, "start_seconds": 1234, "start_microseconds": index,
                    "start_abstime": 1000 + index, "image_uuid": "ba" * 16, "executable_sha256": digest,
                }
                for phase in ("process_before", "process_after"):
                    peer[phase]["identity"] = identity
                for role in ("status", "metrics"):
                    body = peer[role]["body"]
                    raw = f"sample {seq} {peer['peer_id']} {role}".encode()
                    if kind == "preflight" and role == "metrics":
                        raw = f"{gate.INPUT_SLOTS_METRIC} {CEILING[0]}\n".encode()
                    (captures / body["name"]).write_bytes(raw)
                    body.update(bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest())
            name = f"{kind}-{seq:010}.json"
            raw = json.dumps(value).encode()
            (captures / name).write_bytes(raw)
            timing = {"sampling": sampling}
            if seq:
                scheduled = (seq - 1) * geometry.interval_ns
                start = scheduled + lag
                timing = {"scheduled_offset_ns": scheduled, "start_offset_ns": start}
                journal.append({"event": "resource_request", "kind": "sample", "sequence": seq, **timing})
                # Exercise the inclusive start and exclusive response edges of the Rust collector.
                end = (scheduled if seq == geometry.sample_count else start) + timeout - 1
                timing["end_offset_ns"] = end
            journal.append({
                "event": "resource_observation" if seq else "resource_preflight",
                "sequence": seq, "outcome": "complete", **timing,
                "manifest": {"name": name, "bytes": len(raw), "sha256": hashlib.sha256(raw).hexdigest()},
            })
        finish = {"sequence": geometry.captures_per_run, "start_offset_ns": end}
        journal.append({"event": "resource_request", "kind": "finish", **finish})
        journal.append({"event": "resource_collection_finished", **finish, "end_offset_ns": end + timeout - 1,
                        "sampling": sampling})
        selector = hashlib.sha256(f"scaling-account-offset-v1:{trace['seed']}".encode()).digest()
        first = int.from_bytes(selector[:8], "little") % plan_options.accounts
        for row in trace["transactions"]:
            journal.append({
                "event": "request_final",
                "plan": {
                    "cohort": row["cohort"], "sequence": row["sequence"], "logical_id": row["logical_id"],
                    "scheduled_offset_ns": row["scheduled_offset_ns"],
                    "account_index": (first + row["sequence"] - 1) % plan_options.accounts,
                },
                "hash": row["hash"], "offer_offset_ns": row["offer_offset_ns"],
                "acknowledgment_offset_ns": row["acknowledgment"]["offset_ns"],
                "applied_offset_ns": row["applied"]["offset_ns"], "block_height": row["applied"]["block_height"],
                "local_applied_offset_ns": row["offer_offset_ns"] + 1,
                "local_block_height": row["applied"]["block_height"],
                "status_attempts": 2, "local_status_attempts": 1, "submission_finished": True, "failure": None,
            })
        journal.append({"event": "collection_finished", "passed": True, "failure": None})
        (directory / "journal.jsonl").write_text("".join(json.dumps(event) + "\n" for event in journal))
        invocation = hashlib.sha256(f"{pair}:{variant}".encode()).hexdigest()
        receipt = {"invocation_id": invocation, "pair_index": pair, "variant": variant, "seed": trace["seed"]}
        for file, prefix in (("trace.json", "trace"), ("journal.jsonl", "collector_journal")):
            raw = (directory / file).read_bytes()
            receipt[f"{prefix}_bytes"] = len(raw)
            receipt[f"{prefix}_sha256"] = hashlib.sha256(raw).hexdigest()
        record["load"] = {"invocation_id": invocation, "receipt": receipt, "exit_code": 0}
        record["validator_workers"] = plan_options.validator_workers
        record["load_profile"] = plan_options.load_profile
        record["offered_load_tps"] = gate.decimal_text(rate)
        (directory / "run.json").write_text(json.dumps(record))


@pytest.mark.parametrize("workers", [4, None, 5.0])
def test_analyze_rejects_changed_validator_workers(tmp_path, workers):
    write_finished_run(tmp_path, options(), 20 * NS, 20 * NS)
    path = gate.run_directory(tmp_path, 1, "four_lane") / "run.json"
    record = json.loads(path.read_text())
    record["validator_workers"] = workers
    path.write_text(json.dumps(record))
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    assert not verdict["criteria"]["runs_complete"]


def test_analyze_recomputes_the_verdict_from_files(tmp_path, capsys):
    plan_options = options()
    write_finished_run(tmp_path, plan_options, NS // 2, NS // 2)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    # Both variants commit the whole offered 20 tx/s against a 10 tx/s ceiling: the recorded
    # ceiling is wrong, so the ceiling criterion fails while the pair criteria hold.
    assert verdict["throughput_ratio"]["exact"] == "1/1"
    assert verdict["global_ceiling_tps"]["exact"] == "10/1"
    assert verdict["criteria"] == {"runs_complete": True, "throughput": True, "latency": True, "ceiling": False}
    assert verdict["plan"]["offered_load_tps"] == "20"
    summary = json.loads(capsys.readouterr().out)
    assert summary["ok"] is False and summary["release_qualifying"] is False


@pytest.mark.parametrize("file", [
    "journal.jsonl", "trace.json", "captures/sample-0000000041.json",
    "captures/preflight-0000000000-peer-0000-status.body", "captures/sample-0000000041-peer-0003-metrics.body",
])
def test_analyze_rechecks_captures_and_output_identity_instead_of_trusting_run_status(tmp_path, file):
    write_finished_run(tmp_path, options(), 20 * NS, 20 * NS)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_OK
    path = gate.run_directory(tmp_path, 1, "four_lane") / file
    if file.endswith("status.body"):
        path.unlink()
    else:
        path.write_bytes(path.read_bytes() + b" ")
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    assert not verdict["criteria"]["runs_complete"]


@pytest.mark.parametrize(("key", "value"), [("input_slots", 11), ("block_cadence_ms", 1100)])
def test_analyze_rejects_ceiling_inconsistent_with_recorded_inputs(tmp_path, key, value):
    write_finished_run(tmp_path, options(), 20 * NS, 20 * NS)
    # Change both summaries together so agreement between runs cannot catch the mismatch.
    for variant in gate.VARIANTS:
        path = gate.run_directory(tmp_path, 1, variant) / "run.json"
        run = json.loads(path.read_text())
        run["global_ceiling"][key] = value
        path.write_text(json.dumps(run))
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    assert not verdict["criteria"]["runs_complete"]
    assert any("global ceiling differs" in failure for failure in verdict["failures"])


def rewrite_journal_receipt(directory, events):
    journal = directory / "journal.jsonl"
    journal.write_text("".join(json.dumps(event) + "\n" for event in events))
    record = json.loads((directory / "run.json").read_text())
    record["load"]["receipt"].update(collector_journal_sha256=gate.sha256_file(journal),
                                     collector_journal_bytes=journal.stat().st_size)
    (directory / "run.json").write_text(json.dumps(record))


@pytest.mark.parametrize("change", [
    "missing", "duplicate", "reordered", "other_account", "no_plan", "boolean_sequence", "other_hash",
    "wrong_offer", "wrong_ack", "wrong_applied", "wrong_height", "wrong_local_height", "before_offer",
    "warmup_deadline", "late_local", "no_local", "no_global_poll", "no_local_poll", "failed", "unfinished",
    "after_close", "early_result", "missing_close", "failed_collection",
])
def test_analyze_binds_each_final_request_to_the_matched_trace(tmp_path, change):
    plan = options()
    write_finished_run(tmp_path, plan, 20 * NS, 20 * NS)
    directory = gate.run_directory(tmp_path, 1, "four_lane")
    events = [json.loads(line) for line in (directory / "journal.jsonl").read_bytes().splitlines()]
    first = next(i for i, event in enumerate(events) if event["event"] == "request_final")
    warmup = events[first]
    if change == "missing":
        del events[-2]
    elif change == "missing_close":
        events.pop()
    elif change == "after_close":
        events.append(events[-1])
    elif change == "early_result":
        events.insert(1, events.pop(first))
    elif change == "failed_collection":
        events[-1]["failure"] = "observation failed"
    elif change == "duplicate":
        events.insert(-1, events[-2])
    elif change == "reordered":
        events[-2], events[-3] = events[-3], events[-2]
    elif change == "other_account":
        warmup["plan"]["account_index"] = (warmup["plan"]["account_index"] + 1) % plan.accounts
    elif change == "boolean_sequence":
        warmup["plan"]["sequence"] = True
    elif change == "late_local":
        events[-2]["local_applied_offset_ns"] = plan.measurement_ns + plan.drain_ns + 1
    else:
        field, value = {
            "no_plan": ("plan", None), "other_hash": ("hash", events[-2]["hash"]),
            "wrong_offer": ("offer_offset_ns", warmup["offer_offset_ns"] + 1),
            "wrong_ack": ("acknowledgment_offset_ns", warmup["acknowledgment_offset_ns"] + 1),
            "wrong_applied": ("applied_offset_ns", warmup["applied_offset_ns"] + 1),
            "wrong_height": ("block_height", 99), "wrong_local_height": ("local_block_height", 99),
            "before_offer": ("local_applied_offset_ns", warmup["offer_offset_ns"]),
            "warmup_deadline": ("local_applied_offset_ns", 0), "no_local": ("local_applied_offset_ns", None),
            "no_global_poll": ("status_attempts", 0), "no_local_poll": ("local_status_attempts", True),
            "failed": ("failure", "observation failed"), "unfinished": ("submission_finished", 1),
        }[change]
        warmup[field] = value
    rewrite_journal_receipt(directory, events)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    assert not verdict["criteria"]["runs_complete"]
    assert verdict["p95_latency_ratio"] is None


def test_analyze_accepts_local_settlement_at_each_last_allowed_offset(tmp_path):
    plan = options()
    write_finished_run(tmp_path, plan, 20 * NS, 20 * NS)
    directory = gate.run_directory(tmp_path, 1, "four_lane")
    events = [json.loads(line) for line in (directory / "journal.jsonl").read_bytes().splitlines()]
    finals = [event for event in events if event["event"] == "request_final"]
    finals[0]["local_applied_offset_ns"] = -1
    finals[-1]["local_applied_offset_ns"] = plan.measurement_ns + plan.drain_ns
    rewrite_journal_receipt(directory, events)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_OK


@pytest.mark.parametrize(("field", "replacement"), [
    ("account_selection", "round_robin"), ("max_effects_per_account", 2048),
    ("submission_lag_bound_ns", 12_500_001), ("preparation_lookahead", 255),
    ("preparation_concurrency", 4), ("preparation_ahead_ns", NS),
    ("max_submissions", 128), ("max_in_flight", 4095), ("max_status_requests", 32),
    ("poll_interval_ns", 500_000_000), ("poll_interval_ns", 100_000_000.0),
    ("poll_interval_ns", None), ("pair_index", True),
])
def test_analyze_rejects_different_collector_bounds_even_with_matching_receipt(tmp_path, field, replacement):
    write_finished_run(tmp_path, options(), 20 * NS, 20 * NS)
    directory = gate.run_directory(tmp_path, 1, "four_lane")
    events = [json.loads(line) for line in (directory / "journal.jsonl").read_bytes().splitlines()]
    if replacement is None:
        del events[0][field]
    else:
        events[0][field] = replacement
    rewrite_journal_receipt(directory, events)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    assert not verdict["criteria"]["runs_complete"]
    assert verdict["p95_latency_ratio"] is None
    assert any("collector plan differs" in failure for failure in verdict["failures"])


@pytest.mark.parametrize("change", ["account_order", "early_finish", "missing_sample", "failed"])
def test_analyze_rejects_receipted_but_unmatched_or_incomplete_journal(tmp_path, change):
    write_finished_run(tmp_path, options(), 20 * NS, 20 * NS)
    directory = gate.run_directory(tmp_path, 1, "four_lane")
    journal = directory / "journal.jsonl"
    events = [json.loads(line) for line in journal.read_bytes().splitlines()]
    if change == "account_order":
        events[0]["accounts"].reverse()
    elif change == "early_finish":
        next(event for event in events if event["event"] == "resource_collection_finished")["sequence"] -= 1
    elif change == "missing_sample":
        del events[3]
    else:
        events[-1]["passed"] = False
    rewrite_journal_receipt(directory, events)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    assert not verdict["criteria"]["runs_complete"]


@pytest.mark.parametrize("change", [
    "preflight_plan", "finish_plan", "missing_request", "duplicate_request", "wrong_kind",
    "wrong_slot", "before_slot", "late_start", "different_start", "end_before_start",
    "sample_deadline", "endpoint_deadline", "finish_deadline", "overlapping_finish",
])
def test_analysis_replays_the_collectors_resource_clock(tmp_path, change):
    write_finished_run(tmp_path, options(), 20 * NS, 20 * NS)
    directory = gate.run_directory(tmp_path, 1, "four_lane")
    events = [json.loads(line) for line in (directory / "journal.jsonl").read_bytes().splitlines()]
    request, sample = events[4:6]
    endpoint, finish, finished = [e for e in events if e["event"].startswith("resource_")][-3:]
    if change == "preflight_plan":
        events[1]["sampling"]["response_deadline_ns"] += 1
    elif change == "finish_plan":
        finished["sampling"]["final_offset_ns"] -= 1
    elif change == "missing_request":
        events.remove(request)
    elif change == "duplicate_request":
        events.insert(4, request)
    elif change == "wrong_kind":
        finish["kind"] = "sample"
    elif change == "wrong_slot":
        request["scheduled_offset_ns"] = sample["scheduled_offset_ns"] = NS
    elif change == "before_slot":
        request["start_offset_ns"] = sample["start_offset_ns"] = sample["scheduled_offset_ns"] - 1
        sample["end_offset_ns"] = sample["start_offset_ns"] + 1
    elif change == "late_start":
        request["start_offset_ns"] = sample["start_offset_ns"] = sample["start_offset_ns"] + 1
    elif change == "different_start":
        sample["start_offset_ns"] -= 1
    elif change == "end_before_start":
        sample["end_offset_ns"] = sample["start_offset_ns"] - 1
    elif change == "sample_deadline":
        sample["end_offset_ns"] += 1
    elif change == "endpoint_deadline":
        endpoint["end_offset_ns"] += 1
        finish["start_offset_ns"] = finished["start_offset_ns"] = endpoint["end_offset_ns"]
    elif change == "finish_deadline":
        finished["end_offset_ns"] += 1
    else:
        finish["start_offset_ns"] = finished["start_offset_ns"] = endpoint["end_offset_ns"] - 1
        finished["end_offset_ns"] -= 1
    rewrite_journal_receipt(directory, events)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    assert not json.loads((tmp_path / "verdict.json").read_text())["criteria"]["runs_complete"]


@pytest.mark.parametrize("change", [
    "duplicate_pid", "invalid_start", "missing_uid", "wrong_image", "within_sample", "reused_pid", "swapped_peers",
])
def test_analysis_binds_each_probe_to_the_preflight_process_and_pinned_image(tmp_path, change):
    write_finished_run(tmp_path, options(), 20 * NS, 20 * NS)
    directory = gate.run_directory(tmp_path, 1, "four_lane")
    events = [json.loads(line) for line in (directory / "journal.jsonl").read_bytes().splitlines()]
    for event in events:
        if "manifest" not in event:
            continue
        reference = event["manifest"]
        path = directory / "captures" / reference["name"]
        capture = json.loads(path.read_bytes())
        peers = capture["peers"]
        for phase in ("process_before", "process_after"):
            identity = peers[1][phase]["identity"]
            if change == "duplicate_pid":
                identity["pid"] = peers[0][phase]["identity"]["pid"]
            elif change == "invalid_start":
                identity["start_microseconds"] = 1_000_000
            elif change == "missing_uid":
                del identity["uid"]
            elif change == "wrong_image":
                identity["executable_sha256"] = "ab" * 32
            elif event["sequence"] == options().geometry.sample_count:
                if change == "reused_pid":
                    identity["start_abstime"] += 1
                elif change == "within_sample" and phase == "process_after":
                    identity["image_uuid"] = "ab" * 16
                elif change == "swapped_peers":
                    peers[1][phase], peers[2][phase] = peers[2][phase], peers[1][phase]
        path.write_text(json.dumps(capture))
        reference.update(bytes=path.stat().st_size, sha256=gate.sha256_file(path))
    rewrite_journal_receipt(directory, events)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    assert not json.loads((tmp_path / "verdict.json").read_text())["criteria"]["runs_complete"]


def test_analyze_rejects_a_trace_from_another_seed(tmp_path):
    plan_options = options()
    write_finished_run(tmp_path, plan_options, NS // 2, NS // 2)
    trace_path = gate.run_directory(tmp_path, 1, "four_lane") / "trace.json"
    trace = json.loads(trace_path.read_text())
    trace["seed"] = "00" * 32
    trace_path.write_text(json.dumps(trace))
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    assert any("trace rejected" in item for item in verdict["failures"])


def test_analyze_of_a_missing_plan_is_a_harness_error(tmp_path):
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_HARNESS


@pytest.mark.parametrize("profile,expected", [("fixed", "20"), ("proportional", "80")])
def test_load_command_carries_the_exact_schedule_and_probe_inputs(tmp_path, profile, expected):
    plan_options = options(load_profile=profile, max_submission_lag_ms="3")
    command = gate.load_command(
        Path("/bin/iroha"),
        tmp_path / "client0.toml",
        plan_options,
        invocation_id="1" * 64,
        pair=2,
        variant="four_lane",
        seed="ab" * 32,
        accounts=[tmp_path / f"load{index}.toml" for index in range(8)],
        observer_config=tmp_path / "client3.toml",
        trace=tmp_path / "trace.json",
        journal=tmp_path / "journal.jsonl",
        probe_config_path=tmp_path / "probe.json",
        budget_sha256="cd" * 32,
        capture_dir=tmp_path / "captures",
        python=Path("/usr/bin/python3"),
    )
    assert command[:7] == ["/bin/iroha", "--config", str(tmp_path / "client0.toml"), "--fee-payer", "authority", "tx", "load"]

    def value(flag):
        return command[command.index(flag) + 1]

    assert value("--pair-index") == "2" and value("--variant") == "four_lane"
    assert value("--offered-load-tps") == expected and value("--max-submission-lag-ms") == "3"
    assert value("--measurement-seconds") == "40" and value("--drain-seconds") == "40"
    assert value("--resource-worker") == str(gate.NEXUS_DIR / "resource_probe_worker.py")
    assert value("--resource-interval-ms") == "2000" and value("--poll-interval-ms") == "100"
    assert command.count("--account-config") == 8


def test_parse_load_receipt_requires_the_terminal_receipt():
    receipt = {"version": 1, "operation": "transaction_load", "trace_sha256": "ab" * 32}
    assert gate.parse_load_receipt("noise\n" + json.dumps(receipt) + "\n") == receipt
    with pytest.raises(gate.GateError):
        gate.parse_load_receipt("")
    with pytest.raises(gate.GateError):
        gate.parse_load_receipt(json.dumps({"version": 2, "operation": "transaction_load"}))


def test_proportional_plan_has_a_separate_ten_run_ledger():
    plan = gate.resolve_options(gate.build_parser().parse_args(["--load-profile", "proportional"]))
    assert plan.rate == 4
    assert plan.rate_for("four_lane") == 16
    assert plan.max_submission_lag_ms == "15.625"
    ledger = gate.evidence_budget(plan, gate.worker_static_files())
    assert len(ledger.runs) == 10
    record = gate.plan_record(plan, {}, {}, ledger)
    rates = record["schedule"]["variants"]
    assert rates["one_lane"] == {"offered_load_tps": "4", "warmup_requests": 40, "measurement_requests": 160}
    assert rates["four_lane"] == {"offered_load_tps": "16", "warmup_requests": 160, "measurement_requests": 640}
    assert "min_throughput_ratio" not in record["thresholds"]
    assert gate.options_from_plan(record) == plan


def test_proportional_preflight_checks_the_fastest_rate_and_largest_cohort():
    with pytest.raises(ValueError, match="arrival period"):
        gate.validate_options(options(load_profile="proportional"))
    with pytest.raises(ValueError, match="effects per account"):
        gate.validate_options(options(load_profile="proportional", offered_load_tps="100", max_submission_lag_ms="0.5"))
    with pytest.raises(ValueError, match="load-profile"):
        gate.validate_options(options(load_profile="other"))


def test_proportional_replay_never_qualifies_or_accepts_fixed_load_evidence(tmp_path):
    plan = options(load_profile="proportional", offered_load_tps="4", pairs=5)
    write_finished_run(tmp_path, plan, NS // 4, NS, four_tail=230)
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_OK
    verdict = json.loads((tmp_path / "verdict.json").read_text())
    assert verdict["ok"] and not verdict["release_qualifying"]
    assert verdict["load_profile"] == "proportional"
    assert verdict["one_lane"]["offered_load_tps"]["exact"] == "4/1"
    assert verdict["four_lane"]["offered_load_tps"]["exact"] == "16/1"
    assert verdict["p95_latency_ratio"]["decimal"] > 1.25
    assert "max_p95_latency_ratio" not in verdict["thresholds"]
    path = gate.run_directory(tmp_path, 2, "four_lane") / "trace.json"
    original = json.loads(path.read_text())
    wrong_rate = synthetic_trace(2, "four_lane", gate.pair_seed(plan.seed_namespace, 2), 32, [NS] * 160, NS // 4)
    path.write_text(json.dumps(wrong_rate))
    # Bind the wrong schedule to a valid receipt so replay must check the four-lane rate.
    run_path = path.with_name("run.json")
    run = json.loads(run_path.read_text())
    changed = json.loads(run_path.read_text())
    changed["load"]["receipt"].update(trace_bytes=path.stat().st_size, trace_sha256=gate.sha256_file(path))
    run_path.write_text(json.dumps(changed))
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    assert "the schedule has 768" in (tmp_path / "verdict.json").read_text()
    path.write_text(json.dumps(original))
    run["load_profile"] = "fixed"
    run_path.write_text(json.dumps(run))
    assert gate.main(["--analyze", str(tmp_path)]) == gate.EXIT_FAIL
    assert "load profile" in (tmp_path / "verdict.json").read_text()


def test_trace_uses_absolute_offsets_for_fractional_arrival_periods():
    trace = synthetic_trace(warmup=0, latencies=[NS] * 4, period_ns=NS // 3)
    trace["transactions"][-1] = trace_row(trace["seed"], "measurement", 4, NS, NS)
    result = gate.measure_trace(
        trace, pair_index=1, variant="one_lane", seed=trace["seed"],
        schedule=options(offered_load_tps="3", warmup_s="0", measurement_s="1.25"),
    )
    assert result.measurement_requests == 4
