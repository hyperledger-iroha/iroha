"""Bind a reviewed capacity envelope to two authenticated public observations.

Offline only. Dispatch must authenticate the exact receipt bytes and verify
that the signed collector measured both snapshots independently.
"""

import argparse
import hashlib
import json
from pathlib import Path
import sys

import taira_kusd_capacity as c


SCHEMA = "tonswap.taira-dual.services.v2"
def verify_storage(storage):
    c.fields(storage, ("device", "inode", "unrelated_subtrees", "nested", "related_mounts_sha256"),
             "reviewed mount census")
    c.require(storage["device"] == "259:7" and c.count(storage["inode"], "parent inode") == 2,
              "unexpected parent filesystem")
    total = sum(c.count(storage[name], name, 0) for name in ("unrelated_subtrees", "nested"))
    c.require(total <= 65534, "excess mount records")
    c.digest(storage["related_mounts_sha256"], "mount census")
    return storage


def _same(left, right, label):
    # Preserve JSON types even when Python considers 2 and 2.0 equal.
    c.require(c.canonical_sha256(left) == c.canonical_sha256(right), label + " differs")


def _receipt(raw, expected):
    c.digest(expected, "services pin")
    c.require(type(raw) is bytes and hashlib.sha256(raw).hexdigest() == expected,
              "services receipt digest mismatch")
    lines = raw.decode("utf-8").splitlines()
    c.require(len(lines) == 3, "expected three public receipt records")
    first, seen, last = [json.loads(line, object_pairs_hook=c.unique) for line in lines]
    c.fields(first, ("storage_before",), "first mount observation")
    c.fields(seen, ("initial",), "first height observation")
    c.fields(last, ("schema", "host_id", "plan_sha256", "storage_after", "initial", "end",
                    "progress", "start", "finish", "deployment_authorized"), "paired receipt")
    c.require(last["schema"] == SCHEMA and last["deployment_authorized"] is False,
              "expected a read-only v2 receipt")
    baseline = verify_storage(first["storage_before"])
    _same(verify_storage(last["storage_after"]), baseline, "final mount inventory")
    for name in ("initial", "end"):
        c.fields(last[name], ("validators", "heights"), name + " snapshot")
        c.fields(last[name]["heights"], c.INCUMBENTS, name + " heights")
    _same(seen["initial"], last["initial"]["heights"], "initial height projection")
    return last


def evaluate(observation, services, *, services_sha256, plan_sha256, since, through):
    """Return the capacity verdict with both input digests, or raise on any mismatch."""
    pair = _receipt(services, services_sha256)
    report = c.evaluate(observation, plan_sha256=plan_sha256, since=since, through=through)
    plan, sample = observation["plan"], observation["sample"]
    c.require(pair["host_id"] == plan["host_id"] and pair["plan_sha256"] == plan_sha256,
              "receipt belongs to another host or plan")
    c.require(sample["start"] <= c.count(pair["start"], "receipt start")
              <= c.count(pair["finish"], "receipt finish") <= sample["end"],
              "receipt outside the capacity observation")
    c.require(sample["parent"]["device"] == sample["targets"][c.ROOT] == pair["storage_after"]["device"],
              "capacity targets another device")
    initial, end = pair["initial"], pair["end"]
    _same(initial["validators"], plan["baseline"]["validators"], "initial validators")
    _same(end["validators"], sample["incumbents"]["validators"], "final validators")
    _same(end["heights"], sample["heights"], "final heights")
    # capacity.evaluate already checks the complete baseline against the final
    # validators and checks each final height against the agreed anchor.
    advanced = True
    for name in c.INCUMBENTS:
        first = c.count(initial["heights"][name], "initial height")
        final = end["heights"][name]
        c.require(initial["validators"][name]["anchor_height"] <= first <= final,
                  "incumbent height outside the retained range")
        advanced = advanced and first < final
    c.require(pair["progress"] is advanced, "inconsistent progress projection")
    report.update(services_sha256=services_sha256, observation_sha256=c.canonical_sha256(observation),
                  related_mounts_sha256=pair["storage_after"]["related_mounts_sha256"],
                  all_validators_advanced=advanced, deployment_authorized=False)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--services", type=Path, required=True)
    parser.add_argument("--services-sha256", required=True)
    parser.add_argument("--plan-sha256", required=True)
    parser.add_argument("--since", type=int, required=True)
    parser.add_argument("--through", type=int, required=True)
    args = parser.parse_args()
    try:
        observation = json.load(sys.stdin, object_pairs_hook=c.unique)
        report = evaluate(observation, args.services.read_bytes(), services_sha256=args.services_sha256,
                          plan_sha256=args.plan_sha256, since=args.since, through=args.through)
    except (OSError, ValueError, KeyError, TypeError, RecursionError, OverflowError) as exc:
        reason = str(exc) if type(exc) is ValueError else "unreadable or malformed paired evidence"
        report = dict(capacity_and_isolation_ok=False, deployment_authorized=False, errors=[reason])
    print(json.dumps(report, sort_keys=True))
    return 0 if report["capacity_and_isolation_ok"] else 2


if __name__ == "__main__":
    sys.exit(main())
