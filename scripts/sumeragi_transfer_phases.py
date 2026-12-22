#!/usr/bin/env python3
"""Attribute paid-transfer diagnostic timings to each validator, boot and exact candidate."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Any

from sumeragi_soak_logs import parse_signed, parse_timestamp_ms, split_event


def candidate_events(log: Path, packing: list[dict[str, Any]]) -> list[dict[str, Any]]:
    """Collect candidate observations from a validator's JSON stdout for one boot."""
    candidates: dict[tuple[str, int, str], dict] = {}

    def entry(instance: str, height: int, block: str) -> dict:
        key = (instance, height, block)
        if key not in candidates:
            candidates[key] = {
                "peer": log.parent.name, "boot": log.name,
                "instance": instance, "height": height, "block": block,
                "custody": [], "worker": [], "proposals": [], "votes": [], "queued": [], "applied": [],
            }
        return candidates[key]

    with log.open() as stream:
        for line in stream:
            event = split_event(line)
            if event is None:
                continue
            name, timestamp, fields = event
            if name not in (
                "sumeragi block applied", "sumeragi block worker completed",
                "sumeragi certified block queued", "sumeragi payload custody verified",
                "sumeragi record durable", "sumeragi fresh proposal packed",
            ):
                continue
            if not timestamp:
                raise ValueError(f"missing timestamp for {name} in {log}")
            when = parse_timestamp_ms(timestamp)
            if name == "sumeragi fresh proposal packed":
                # The builder has no authenticated block hash yet. A retry or
                # superseded build can share a height and view with a later one.
                packing.append({
                    "peer": log.parent.name, "boot": log.name, "at_ms": when,
                    **{key: int(fields[key]) for key in (
                        "height", "view", "exec_budget_ms", "input_limit", "pending_before",
                        "slots", "candidates", "inspected", "byte_skips", "selected_bytes",
                        "initially_selected", "included", "merged", "wire_bytes", "max_bytes",
                    )},
                })
                continue
            instance, height = fields["instance"], int(fields["height"])
            if name == "sumeragi record durable":
                signed = parse_signed(fields["signed"])
                # The proposal can be a reservation. The record does not
                # establish a signature, dispatch, or any execution result.
                if signed.proposal is not None:
                    view, block = signed.proposal
                    entry(instance, height, block)["proposals"].append({"view": view, "at_ms": when})
                for kind, vote in (("prepare", signed.prepare), ("lock", signed.lock)):
                    if vote:
                        view, block, result = vote
                        entry(instance, height, block)["votes"].append(
                            {"kind": kind, "view": view, "result": result, "at_ms": when}
                        )
                continue
            candidate = entry(instance, height, fields["block"])
            if name == "sumeragi payload custody verified":
                candidate["custody"].append({
                    "at_ms": when, "origin": fields["origin"], "proposer": int(fields["proposer"]),
                    "payload_bytes": int(fields["payload_bytes"]),
                })
            elif name == "sumeragi block worker completed":
                candidate["worker"].append({
                    "phase": fields["phase"], "outcome": fields["outcome"],
                    "certified": fields["certified"], "elapsed_us": int(fields["elapsed_us"]),
                    "end_ms": when,
                })
            else:
                terminal = "queued" if name == "sumeragi certified block queued" else "applied"
                candidate[terminal].append({
                    "view": int(fields["view"]), "result": fields["result"], "at_ms": when,
                })
    return [candidates[key] for key in sorted(candidates)]


def applied_intervals(candidate: dict, applied: dict) -> dict:
    """Measure only observed, ordered boundaries for this applied view and result."""
    def same_certificate(event: dict) -> bool:
        return event["view"] == applied["view"] and event["result"] == applied["result"]

    def difference(end: float | None, start: float | None) -> float | None:
        if start is None or end is None or end < start:
            return None
        return round(end - start, 3)

    custody = min((e["at_ms"] for e in candidate["custody"]), default=None)
    proposal = min((
        e["at_ms"] for e in candidate["proposals"] if e["view"] == applied["view"]
    ), default=None)
    queued = min((e["at_ms"] for e in candidate["queued"] if same_certificate(e)), default=None)
    votes = [e for e in candidate["votes"] if same_certificate(e)]
    prepare = min((e["at_ms"] for e in votes if e["kind"] == "prepare"), default=None)
    lock = min((e["at_ms"] for e in votes if e["kind"] == "lock"), default=None)
    executed = max((
        e["end_ms"] for e in candidate["worker"]
        if e["phase"] == "execute" and e["outcome"] == "ok" and not e["certified"]
        and prepare is not None and e["end_ms"] <= prepare
    ), default=None)

    return {
        "view": applied["view"], "result": applied["result"],
        "custody_to_apply_ms": difference(applied["at_ms"], custody),
        "custody_to_commit_queued_ms": difference(queued, custody),
        "custody_to_execution_end_ms": difference(executed, custody),
        "custody_to_durable_proposal_record_ms": difference(proposal, custody),
        "execution_end_to_durable_proposal_record_ms": difference(proposal, executed),
        "durable_proposal_record_to_durable_prepare_vote_ms": difference(prepare, proposal),
        "execution_end_to_durable_prepare_vote_ms": difference(prepare, executed),
        "durable_prepare_vote_to_durable_lock_ms": difference(lock, prepare),
        "durable_lock_to_commit_queued_ms": difference(queued, lock),
        "commit_queued_to_apply_ms": difference(applied["at_ms"], queued),
    }


def report(directory: Path) -> dict:
    """Read each validator boot independently, retaining retries and unfinished candidates."""
    logs = sorted(directory.glob("*/run-*-stdout.log"))
    packing = []
    rows = [row for log in logs for row in candidate_events(log, packing)]
    if not any(row["worker"] for row in rows):
        raise ValueError(f"no per-block worker audit events under {directory}")
    for row in rows:
        row["intervals"] = [applied_intervals(row, applied) for applied in row["applied"]]
    return {
        "logs": [str(log.relative_to(directory)) for log in logs],
        "clock": "Local event timestamps in Unix milliseconds. Worker service uses monotonic microseconds.",
        "attribution": (
            "Worker and custody observations identify a block. Votes and certificates also "
            "identify their view and result. The execution endpoint is the last successful "
            "local execution of that block before the matching durable prepare vote. "
            "The first durable proposal record for the applied view may be a reservation. "
            "It has no result or proof of dispatch. Packing attempts are local and may be "
            "superseded before signing."
        ),
        "packing": packing,
        "candidates": rows,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="directory containing per-peer stdout logs")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    data = json.dumps(report(args.directory), indent=2)
    if args.output:
        args.output.write_text(data + "\n")
    else:
        print(data)
