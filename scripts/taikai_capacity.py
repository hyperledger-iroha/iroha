#!/usr/bin/env python3
"""Size independent Torii source spools for synchronized, indivisible Taikai streams.

Each rendition contributes one distinct ticket per stream per segment starting at
t=0. One producer account publishes all of them. Every spool has the same
budget and reservations. Exit 1 means the full workload exceeds one spool. The projection assumes repeated manifest geometry
and timely reclamation. It does not authenticate manifests, route streams or
predict I/O throughput, lock contention, repairs or other traffic.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path


# Checked against Torii, the DA geometry and the publisher in taikai_capacity_test.py.
BLOCK = 4096
MAX_TICKETS = 4096
SHARE_OF_FREE = 3
MAX_CHUNKS = 16 * 1024
MAX_LENGTH = 2 * 1024 * 1024
DEFAULT_BUDGET = 4_294_967_296
DEFAULT_HOT = 86_400
DEFAULT_COLD = 1_209_600
DEFAULT_SEGMENT_US = 2_000_000
U64_MAX = (1 << 64) - 1
US = 1_000_000


def _integer(number: int, field: str, minimum: int = 0, maximum: int = U64_MAX) -> int:
    if type(number) is not int or not minimum <= number <= maximum:
        raise ValueError(f"{field} must be an integer in {minimum}..{maximum}")
    return number


def ticket_charge(lengths: list[int]) -> int:
    """Match source_quota::Reservation::new including parity and the largest staging file."""
    _integer(len(lengths), "chunk count", 1, MAX_CHUNKS)
    extents = []
    for length in lengths:
        _integer(length, "chunk length", 1, MAX_LENGTH)
        extents.append(((length + BLOCK - 1) // BLOCK + 1) * BLOCK)
    # Source directory and completion marker, plus the Taikai publication marker.
    return 2 * BLOCK + 2 * BLOCK + sum(extents) + max(extents)


def producer_share(free: int, tickets: int) -> int:
    """Match source_quota::admit for a producer that would hold this many tickets.

    A first ticket needs only free space. With more, the producer may hold
    SHARE_OF_FREE times what it leaves free.
    """
    return free if tickets <= 1 else free * SHARE_OF_FREE // (SHARE_OF_FREE + 1)


def _manifest(path: str) -> tuple[list[int], int, int]:
    """Read the accounting inputs of a DaManifestV1 JSON sidecar."""
    with Path(path).open("rb") as source:
        data = source.read((16 << 20) + 1)
    if len(data) > (16 << 20):
        raise ValueError(f"{path} exceeds the 16 MiB JSON input bound")
    manifest = json.loads(data)
    if (
        not isinstance(manifest, dict)
        or type(manifest.get("version")) is not int
        or manifest["version"] != 1
        or manifest.get("blob_class") != {"class": "TaikaiSegment", "value": None}
    ):
        raise ValueError(f"{path} must be a Taikai DaManifestV1 JSON sidecar")
    chunks = manifest.get("chunks")
    policy = manifest.get("retention_policy")
    if not isinstance(chunks, list) or not isinstance(policy, dict):
        raise ValueError(f"{path} needs chunks and retention_policy")
    lengths = []
    for index, chunk in enumerate(chunks):
        if not isinstance(chunk, dict) or _integer(chunk.get("index"), "chunk index") != index:
            raise ValueError(f"{path} chunk indices must be consecutive from zero")
        lengths.append(chunk.get("length"))
    hot = _integer(policy.get("hot_retention_secs"), "hot_retention_secs")
    cold = _integer(policy.get("cold_retention_secs"), "cold_retention_secs")
    issued = _integer(manifest.get("issued_at_unix"), "issued_at_unix")
    _integer(issued + max(1, hot, cold), "retention deadline")
    return lengths, hot, cold


def _renditions(args: argparse.Namespace) -> dict:
    renditions = {}
    for is_file, specs in ((False, args.chunks), (True, args.manifest)):
        for spec in specs:
            name, _, value = spec.partition("=")
            if not name.strip() or not value or name in renditions:
                raise ValueError("each rendition needs a unique NAME=VALUE")
            if is_file:
                lengths, hot, cold = _manifest(value)
            else:
                lengths = [int(length) for length in value.split(",")]
                hot, cold = DEFAULT_HOT, DEFAULT_COLD
            if args.hot_retention_secs is not None:
                hot = _integer(args.hot_retention_secs, "--hot-retention-secs")
            if args.cold_retention_secs is not None:
                cold = _integer(args.cold_retention_secs, "--cold-retention-secs")
            # The later of manifest issue and server assignment starts the clock.
            lifetime = _integer(max(hot, cold, 1) + args.issued_ahead_secs, "retention lifetime")
            held = lifetime + args.finalized_lag_secs
            renditions[name] = {
                "chunks": len(lengths),
                "charge_bytes": ticket_charge(lengths),
                "hot_retention_secs": hot,
                "cold_retention_secs": cold,
                "expires_after_assignment_secs": lifetime,
                "batches_until_expiry": None if args.no_finality else (
                    (held * US + args.segment_duration_us - 1) // args.segment_duration_us
                ),
            }
    if not renditions:
        raise ValueError("supply --chunks or --manifest for each rendition")
    return renditions


def plan(args: argparse.Namespace) -> dict:
    """Bound the peak live set and find the first batch that cannot fit in full."""
    streams = _integer(args.streams, "--streams", 1)
    period = _integer(args.segment_duration_us, "--segment-duration-us", 1, (1 << 32) - 1)
    budget = _integer(args.budget_bytes, "--budget-bytes", 1)
    _integer(args.finalized_lag_secs, "--finalized-lag-secs")
    _integer(args.issued_ahead_secs, "--issued-ahead-secs")
    ceilings = {"bytes": budget, "tickets": MAX_TICKETS}
    reserved = {
        "bytes": _integer(args.reserved_bytes, "--reserved-bytes", 0, budget),
        "tickets": _integer(args.reserved_tickets, "--reserved-tickets", 0, MAX_TICKETS),
    }
    renditions = _renditions(args)

    def stream_demand(batches: int) -> dict:
        tickets = charge = 0
        for rung in renditions.values():
            expiry = rung["batches_until_expiry"]
            active = batches if expiry is None else min(batches, expiry)
            tickets += active
            charge += active * rung["charge_bytes"]
        return {"tickets": tickets, "bytes": charge}

    def demand(batches: int) -> dict:
        return {key: streams * n for key, n in stream_demand(batches).items()}

    def share(tickets: int) -> dict:
        """What one producer may hold of each resource with this many tickets."""
        return {
            key: producer_share(limit - reserved[key], tickets)
            for key, limit in ceilings.items()
        }

    def limits(own: dict) -> list[str]:
        return [key for key, limit in share(own["tickets"]).items() if own[key] > limit]

    # Until the last rung reaches steady state, each batch adds at least
    # one ticket. The ticket cap therefore bounds the binary search.
    steady = None if args.no_finality else max(
        rung["batches_until_expiry"] for rung in renditions.values()
    )
    low, high = 0, min(steady or MAX_TICKETS + 1, MAX_TICKETS + 1)
    refusal = None
    if limits(demand(high)):
        while low + 1 < high:
            mid = (low + high) // 2
            if limits(demand(mid)):
                high = mid
            else:
                low = mid
        refusal = {"at_us": low * period, "limits": limits(demand(high))}

    batches = steady
    if args.duration_secs is not None:
        duration = _integer(args.duration_secs, "--duration-secs", 1)
        batches = (duration * US + period - 1) // period
    own = None if batches is None else demand(batches)
    exceeded = ["bytes", "tickets"] if own is None else limits(own)
    peak = None if own is None else {key: reserved[key] + n for key, n in own.items()}
    # Floor each resource independently before dividing the workload. Free
    # space on two spools cannot be combined to hold a single stream.
    per_stream = None if batches is None else stream_demand(batches)
    capacity = {
        key: 0 if per_stream is None else limit // per_stream[key]
        for key, limit in share(2).items()
    }
    whole = min(capacity.values())
    if not whole and per_stream is not None and not limits(per_stream):
        # A stream that consists of one ticket is this producer's first in the spool.
        whole = 1
        capacity = {key: max(1, count) for key, count in capacity.items()}
    return {
        "fits": not exceeded,
        "duration_secs": args.duration_secs,
        "streams": streams,
        "segment_duration_us": period,
        "tickets_per_second": streams * len(renditions) * US / period,
        "finalized_lag_secs": None if args.no_finality else args.finalized_lag_secs,
        "issued_ahead_secs": args.issued_ahead_secs,
        "reserved": reserved,
        "budget": ceilings,
        "producer_share": share(2 if own is None else own["tickets"]),
        "renditions": renditions,
        "required_peak": peak,
        "per_stream_peak": per_stream,
        "stream_capacity_by_limit": capacity,
        "max_whole_streams_per_spool": whole,
        "minimum_independent_spools": (streams + whole - 1) // whole if whole else None,
        "exceeded": exceeded,
        "continuous_first_incomplete_batch": refusal,
        "saturation_persists_without_finality": args.no_finality,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chunks", action="append", default=[], metavar="NAME=LENGTH,...",
                        help="all data and parity lengths in manifest order, once per rendition")
    parser.add_argument("--manifest", action="append", default=[], metavar="NAME=FILE",
                        help="representative Taikai DA manifest JSON, once per rendition")
    parser.add_argument("--streams", type=int, default=1, help="synchronized copies of this ladder")
    parser.add_argument("--segment-duration-us", type=int, default=DEFAULT_SEGMENT_US)
    parser.add_argument("--duration-secs", type=int, help="event length, default continuous")
    parser.add_argument("--budget-bytes", type=int, default=DEFAULT_BUDGET)
    parser.add_argument("--reserved-bytes", type=int, default=0, help="existing non-expiring charge of other producers")
    parser.add_argument("--reserved-tickets", type=int, default=0,
                        help="existing non-expiring tickets of other producers")
    parser.add_argument("--hot-retention-secs", type=int, help="override all policies in this model")
    parser.add_argument("--cold-retention-secs", type=int, help="override all policies in this model")
    parser.add_argument("--issued-ahead-secs", type=int, default=0,
                        help="manifest clock lead over server assignment")
    clock = parser.add_mutually_exclusive_group()
    clock.add_argument("--finalized-lag-secs", type=int, help="constant delay to finality, default 0")
    clock.add_argument("--no-finality", action="store_true", help="no finalized clock, no reclamation")
    args = parser.parse_args()
    if args.finalized_lag_secs is None:
        args.finalized_lag_secs = 0
    try:
        result = plan(args)
    except (ValueError, OSError, RecursionError) as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2))
    return 0 if result["fits"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
