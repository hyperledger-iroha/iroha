#!/usr/bin/env python3
"""Attribute paid-transfer diagnostic timings to each validator, boot and exact candidate."""

from __future__ import annotations

import argparse
import json
import re
from collections import defaultdict
from collections.abc import Mapping
from pathlib import Path
from typing import Any

from sumeragi_soak_logs import parse_signed, parse_timestamp_ms, split_event

_BUILD_STAGES = ("demand", "merge", "parent", "selection", "assembly", "encoding")
_BUILD_TIMINGS = tuple(stage + "_us" for stage in _BUILD_STAGES)
_HASH = re.compile("[0-9a-f]{64}")


def _attempt_counts(log: Path, fields: Mapping[str, Any], *keys: str) -> dict[str, int]:
    """Read the driver's unsigned counters without rounding or supplying missing values."""
    counts = {}
    for key in keys:
        value = fields.get(key)
        if type(value) is not int or not 0 <= value < 2**64:
            raise ValueError(f"invalid {key} for {fields['message']} in {log}")
        counts[key] = value
    return counts


def candidate_events(
    log: Path, packing: list[dict[str, Any]], persistence: list[dict[str, Any]],
    builds: list[dict[str, Any]],
    *, window: tuple[float, float] | None = None,
) -> list[dict[str, Any]]:
    """Collect candidate observations from a validator's JSON stdout for one boot."""
    candidates: dict[tuple[str, int, str], dict] = {}
    first_rows = {}
    observations = 0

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
            admitted = name == "sumeragi payload row admitted"
            if name not in (
                "sumeragi block applied", "sumeragi block worker completed",
                "sumeragi certified block queued", "sumeragi payload custody verified",
                "sumeragi record durable", "sumeragi fresh proposal packed",
                "sumeragi persistence attempt", "sumeragi global proposal attempt",
            ) and not (window is not None and admitted):
                continue
            if not timestamp:
                raise ValueError(f"missing timestamp for {name} in {log}")
            when = parse_timestamp_ms(timestamp)
            first = None
            if window is not None:
                # A durable record repeats earlier statements. Keep the first
                # observation of each boundary even if it predates the load.
                if when > window[1] or (when < window[0] and not admitted and name not in (
                    "sumeragi record durable", "sumeragi certified block queued",
                    "sumeragi payload custody verified",
                )):
                    continue
                observations += 1
                if observations > 50_000:
                    raise ValueError("too many scaling observations for one boot")
                if admitted or (name == "sumeragi payload custody verified" and fields["origin"] == "network_rows"):
                    # A retry for the same block can use an entirely new acquisition.
                    source = tuple(fields[k] for k in (
                        "process_id", "acquisition", "instance", "height", "block", "availability_digest",
                    ))
                    if admitted:
                        first_rows.setdefault(source, when)
                        continue
                    first = first_rows.pop(source, None)
            if name == "sumeragi global proposal attempt":
                # Retried or retained work can share a height and view. Keep
                # every call independent of packing and signed observations.
                counts = _attempt_counts(
                    log, fields, "height", "view", "elapsed_us", *_BUILD_TIMINGS,
                    "merge_walks", "merge_opens",
                )
                stage, outcome = fields.get("stage"), fields.get("outcome")
                durations = [counts[key] for key in _BUILD_TIMINGS]
                if (
                    stage not in _BUILD_STAGES
                    or outcome not in ("ready", "empty", "retry", "deferred", "recovery_required")
                    or sum(durations) > counts["elapsed_us"]
                    or any(durations[_BUILD_STAGES.index(stage) + 1:])
                    or (stage == "demand" and (counts["merge_walks"] or counts["merge_opens"]))
                ):
                    raise ValueError(f"invalid global proposal attempt in {log}")
                builds.append({
                    "peer": log.parent.name, "boot": log.name, "end_ms": when,
                    "stage": stage, "outcome": outcome, **counts,
                })
                continue
            if name == "sumeragi persistence attempt":
                # A record can cover multiple statements at this height. Never
                # infer its candidate from a neighbouring body or durable event.
                phase, outcome = fields.get("phase"), fields.get("outcome")
                instance, block = fields.get("instance"), fields.get("block")
                counts = _attempt_counts(log, fields, "height", "elapsed_us")
                if (
                    phase not in ("body", "record") or outcome not in ("ok", "retry")
                    or not isinstance(instance, str) or not _HASH.fullmatch(instance)
                    or (phase == "body" and (not isinstance(block, str) or not _HASH.fullmatch(block)))
                    or (phase == "record" and "block" in fields)
                ):
                    raise ValueError(f"invalid persistence attempt in {log}")
                persistence.append({
                    "peer": log.parent.name, "boot": log.name, "end_ms": when,
                    "instance": instance, "phase": phase, "outcome": outcome, **counts,
                    **({"block": block} if phase == "body" else {}),
                })
                continue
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
                observation = {
                    "at_ms": when, "origin": fields["origin"], "proposer": int(fields["proposer"]),
                    "payload_bytes": int(fields["payload_bytes"]),
                }
                if first is not None and window is not None and window[0] <= first <= when:
                    observation["first_row_to_custody_ms"] = round(when - first, 3)
                candidate["custody"].append(observation)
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


def applied_intervals(candidate: dict, applied: dict, *, since_ms: float | None = None) -> dict:
    """Measure only observed, ordered boundaries for this applied view and result."""
    def same_certificate(event: dict) -> bool:
        return event["view"] == applied["view"] and event["result"] == applied["result"]

    def difference(end: float | None, start: float | None) -> float | None:
        if start is None or end is None or end < start or (since_ms is not None and start < since_ms):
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


def scaling_timings(
    logs: list[Path], window: tuple[float, float], global_instance: str, lane_instances: set[str],
) -> dict[str, dict[str, dict[str, float]]]:
    """Pool load-window service times after shutdown. Emit only fixed names and numbers."""
    if not logs or len(logs) > 4 or global_instance in lane_instances or window[1] <= window[0]:
        raise ValueError("ambiguous scaling evidence")
    samples = defaultdict(lambda: defaultdict(list))

    def scope(instance: str) -> str:
        if instance == global_instance:
            return "global"
        if instance in lane_instances:
            return "lane"
        raise ValueError("unknown instance in scaling evidence")

    for log in logs:
        if log.stat().st_size > 64 * 1024 * 1024:
            raise ValueError("scaling boot log too large")
        packing, persistence, builds = [], [], []
        rows = candidate_events(log, packing, persistence, builds, window=window)
        if not any(row["instance"] == global_instance and row["worker"] for row in rows):
            raise ValueError("missing global worker observations for a peer")
        for attempt in builds:
            group = "build_" + attempt["outcome"]
            for key in (*_BUILD_TIMINGS, "elapsed_us", "merge_walks", "merge_opens"):
                samples[group][key].append(attempt[key])
        for attempt in packing:
            for key in ("pending_before", "slots", "inspected", "byte_skips", "included", "merged", "wire_bytes"):
                samples["packing"][key].append(attempt[key])
        for write in persistence:
            metric = write["phase"] + "_" + write["outcome"] + "_us"
            samples[scope(write["instance"])][metric].append(write["elapsed_us"])
        for row in rows:
            if not (row["worker"] or row["applied"] or any(c["at_ms"] >= window[0] for c in row["custody"])):
                continue
            group = samples[scope(row["instance"])]
            for custody in row["custody"]:
                if "first_row_to_custody_ms" in custody:
                    group["first_row_to_custody_ms"].append(custody["first_row_to_custody_ms"])
            for worker in row["worker"]:
                if worker["phase"] not in ("execute", "prepare", "append", "publish"):
                    raise ValueError("invalid worker phase")
                suffix = "_ok_us" if worker["outcome"] == "ok" else "_other_us"
                group[worker["phase"] + suffix].append(worker["elapsed_us"])
            for applied in row["applied"]:
                for key, value in applied_intervals(row, applied, since_ms=window[0]).items():
                    if key.endswith("_ms") and value is not None:
                        group[key].append(value)
    result = {}
    for group, series in samples.items():
        result[group] = {}
        for key, values in series.items():
            values.sort()
            n = len(values)
            result[group][key] = {
                "n": n, "sum": round(sum(values), 3),
                "p50": values[(n - 1) // 2], "p95": values[(95 * n - 1) // 100],
            }
    return result


def report(directory: Path) -> dict:
    """Read each validator boot independently, retaining retries and unfinished candidates."""
    logs = sorted(directory.glob("*/run-*-stdout.log"))
    packing = []
    persistence = []
    builds = []
    rows = [row for log in logs for row in candidate_events(log, packing, persistence, builds)]
    if not any(row["worker"] for row in rows):
        raise ValueError(f"no per-block worker audit events under {directory}")
    for row in rows:
        row["intervals"] = [applied_intervals(row, applied) for applied in row["applied"]]
    return {
        "logs": [str(log.relative_to(directory)) for log in logs],
        "clock": "Local event timestamps in Unix milliseconds. Service times use monotonic microseconds.",
        "attribution": (
            "Worker and custody observations identify a block. Votes and certificates also "
            "identify their view and result. The execution endpoint is the last successful "
            "local execution of that block before the matching durable prepare vote. "
            "The first durable proposal record for the applied view may be a reservation. "
            "It has no result or proof of dispatch. Packing attempts are local and may be "
            "superseded before signing. Global builds are separate calls, including retries "
            "and retained paths. Persistence attempts measure storage service only. "
            "Only body attempts identify a block. Record attempts supply no signing evidence."
        ),
        "packing": packing,
        "builds": builds,
        "persistence": persistence,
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
