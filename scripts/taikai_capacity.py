#!/usr/bin/env python3
"""Size the local media storage of a Torii operator for live Taikai streams.

Each rendition stores one fragment per segment duration, and Torii keeps it for the
longer of its hot and cold retention. Exit 1 means that the streams exceed the budget of
one stream, of one account or of the operator. The projection assumes fragments of a constant size and a chain
that keeps finalizing blocks. It does not predict throughput or other traffic.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path


# Checked against Torii, its defaults and the publisher in taikai_capacity_test.py.
BLOCK = 4096
MAX_CHUNKS = 16 * 1024
MAX_LENGTH = 2 * 1024 * 1024
DEFAULT_BUDGET = 34_359_738_368
DEFAULT_STREAM_BUDGET = 6_442_450_944
DEFAULT_HOT = 3_600
DEFAULT_COLD = 3_600
DEFAULT_SEGMENT_US = 2_000_000
MIN_SHARD = 16 * 1024
MAX_SHARD = 256 * 1024
DATA_SHARDS = 10
PARITY_SHARDS = 2
# Signed names, timing, the stream reference and a typical initialization segment.
DEFAULT_METADATA = 4096
U64_MAX = (1 << 64) - 1
US = 1_000_000


def _integer(number: int, field: str, minimum: int = 0, maximum: int = U64_MAX) -> int:
    if type(number) is not int or not minimum <= number <= maximum:
        raise ValueError(f"{field} must be an integer in {minimum}..{maximum}")
    return number


def fragment_charge(lengths: list[int], metadata: int = DEFAULT_METADATA) -> int:
    """Match source_quota::Reservation::new for a paid fragment."""
    _integer(len(lengths), "chunk count", 1, MAX_CHUNKS)
    extents = [
        ((_integer(length, "chunk length", 1, MAX_LENGTH) + BLOCK - 1) // BLOCK + 1) * BLOCK
        for length in lengths
    ]
    copied = 3 * 96 * len(lengths) + 6 * metadata
    evidence = (16 + (copied + BLOCK - 1) // BLOCK) * BLOCK
    return 3 * BLOCK + evidence + sum(extents)


def fragment_shards(length: int) -> list[int]:
    """Shard lengths that the publisher chooses by default, with 10+2 erasure coding."""
    _integer(length, "fragment length", 1)
    size = MIN_SHARD
    while size < MAX_SHARD and size * DATA_SHARDS < length:
        size *= 2
    data = [min(size, length - start) for start in range(0, length, size)]
    stripes = (len(data) + DATA_SHARDS - 1) // DATA_SHARDS
    return data + [size] * (stripes * PARITY_SHARDS)


def _manifest(path: str) -> tuple[list[int], int]:
    """Read shard lengths and the retention of a DaManifestV1 JSON sidecar."""
    with Path(path).open("rb") as source:
        data = source.read((16 << 20) + 1)
    if len(data) > (16 << 20):
        raise ValueError(f"{path} exceeds the 16 MiB JSON input bound")
    manifest = json.loads(data)
    if (
        not isinstance(manifest, dict)
        or manifest.get("version") != 1
        or manifest.get("blob_class") != {"class": "TaikaiSegment", "value": None}
        or not isinstance(manifest.get("chunks"), list)
        or not isinstance(manifest.get("retention_policy"), dict)
    ):
        raise ValueError(f"{path} must be a Taikai DaManifestV1 JSON sidecar")
    lengths = []
    for index, chunk in enumerate(manifest["chunks"]):
        if not isinstance(chunk, dict) or chunk.get("index") != index:
            raise ValueError(f"{path} chunk indices must be consecutive from zero")
        lengths.append(chunk.get("length"))
    policy = manifest["retention_policy"]
    hot = _integer(policy.get("hot_retention_secs"), "hot_retention_secs")
    cold = _integer(policy.get("cold_retention_secs"), "cold_retention_secs")
    return lengths, max(hot, cold)


def plan(args: argparse.Namespace) -> dict:
    """Peak storage of one stream, of the busiest account and of the whole operator."""
    streams = _integer(args.streams, "--streams", 1)
    accounts = _integer(args.accounts, "--accounts", 1)
    period = _integer(args.segment_duration_us, "--segment-duration-us", 1, (1 << 32) - 1)
    budget = _integer(args.budget_bytes, "--budget-bytes", 1)
    stream_budget = _integer(args.stream_budget_bytes, "--stream-budget-bytes", 1, budget)
    reserved = _integer(args.reserved_bytes, "--reserved-bytes", 0, budget)
    lag = _integer(args.finalized_lag_secs, "--finalized-lag-secs")
    metadata = _integer(args.metadata_bytes, "--metadata-bytes")
    renditions = {}
    per_stream = 0
    for kind, specs in (("kbps", args.kbps), ("chunks", args.chunks), ("file", args.manifest)):
        for spec in specs:
            name, _, value = spec.partition("=")
            if not name.strip() or not value or name in renditions:
                raise ValueError("each rendition needs a unique NAME=VALUE")
            retention = max(DEFAULT_HOT, DEFAULT_COLD)
            if kind == "file":
                lengths, retention = _manifest(value)
            elif kind == "chunks":
                lengths = [int(length) for length in value.split(",")]
            else:
                rate = _integer(int(value), "--kbps", 1, 10_000_000)
                lengths = fragment_shards((rate * 1_000 * period + 8 * US - 1) // (8 * US))
            if args.retention_secs is not None:
                retention = _integer(args.retention_secs, "--retention-secs")
            held = max(retention, 1) + lag
            if args.duration_secs is not None:
                held = min(held, _integer(args.duration_secs, "--duration-secs", 1))
            charge = fragment_charge(lengths, metadata)
            fragments = (held * US + period - 1) // period
            per_stream += charge * fragments
            renditions[name] = {
                "charge_bytes": charge,
                "retention_secs": retention,
                "peak_fragments": fragments,
            }
    if not renditions:
        raise ValueError("supply --kbps, --chunks or --manifest for each rendition")
    required = reserved + streams * per_stream
    # Torii leaves a quarter of the operator budget to ordinary DA producers.
    paid_budget = min(budget - budget // 4, budget - reserved)
    # One account leaves half of that part to the others, but can always use one stream budget.
    account_budget = max((budget - budget // 4) // 2, stream_budget)
    exceeded = []
    if per_stream > stream_budget:
        exceeded.append("stream")
    if (streams + accounts - 1) // accounts * per_stream > account_budget:
        exceeded.append("account")
    if streams * per_stream > paid_budget:
        exceeded.append("operator")
    return {
        "fits": not exceeded,
        "exceeded": exceeded,
        "renditions": renditions,
        "stream_peak_bytes": per_stream,
        "operator_peak_bytes": required,
        "stream_budget_bytes": stream_budget,
        "account_budget_bytes": account_budget,
        "operator_budget_bytes": budget,
        "paid_stream_budget_bytes": paid_budget,
        "streams_that_fit": 0 if "stream" in exceeded else paid_budget // per_stream,
        "streams_per_account": 0 if "stream" in exceeded else
        min(account_budget, paid_budget) // per_stream,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kbps", action="append", default=[], metavar="NAME=RATE",
                        help="average bit rate with the default shards, once per rendition")
    parser.add_argument("--manifest", action="append", default=[], metavar="NAME=FILE",
                        help="representative Taikai DA manifest JSON, once per rendition")
    parser.add_argument("--chunks", action="append", default=[], metavar="NAME=LENGTH,...",
                        help="all data and parity shard lengths, once per rendition")
    parser.add_argument("--streams", type=int, default=1, help="streams with this ladder")
    parser.add_argument("--accounts", type=int, default=1,
                        help="accounts that open these streams, in equal parts")
    parser.add_argument("--segment-duration-us", type=int, default=DEFAULT_SEGMENT_US)
    parser.add_argument("--duration-secs", type=int, help="event length, default continuous")
    parser.add_argument("--retention-secs", type=int, help="override the retention of all renditions")
    parser.add_argument("--finalized-lag-secs", type=int, default=0,
                        help="delay until finalized time passes a deadline, including idle blocks")
    parser.add_argument("--budget-bytes", type=int, default=DEFAULT_BUDGET,
                        help="torii.da_ingest.source_storage_budget_bytes")
    parser.add_argument("--stream-budget-bytes", type=int, default=DEFAULT_STREAM_BUDGET,
                        help="torii.da_ingest.stream_storage_budget_bytes")
    parser.add_argument("--reserved-bytes", type=int, default=0, help="storage used by other data")
    parser.add_argument("--metadata-bytes", type=int, default=DEFAULT_METADATA,
                        help="signed metadata per fragment, including the initialization segment")
    args = parser.parse_args()
    try:
        result = plan(args)
    except (TypeError, ValueError, OSError, RecursionError) as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2))
    return 0 if result["fits"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
