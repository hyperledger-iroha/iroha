#!/usr/bin/env python3
"""Bound diagnostic String storage on specific V1 canonical worker failures.

Python 3.11+, standard library only. Run from the checkout. --output accepts
a new file. --require-complete refuses the partial result. No build, worker
execution or production qualification is performed.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import sys
import tomllib

if __package__:
    from .parliament_ballot_arena_model import block_bytes
else:
    from parliament_ballot_arena_model import block_bytes


ROOT = Path(__file__).resolve().parents[1]
BALLOT = "crates/iroha_data_model/src/governance/anonymous_ballot/"
WORKER = "crates/iroha_parliament_ballot/examples/canonical_resource_probe/"
SOURCES = (
    "rust-toolchain.toml", "scripts/parliament_ballot_arena_model.py",
    "crates/norito/src/lib.rs", "crates/norito/src/core.rs",
    "crates/norito/src/core/decode_attempt.rs", "crates/norito/src/core/encode_frames.rs",
    "crates/iroha_parliament_ballot/src/ballot/block.rs",
    "crates/iroha_parliament_ballot_proof/examples/resource_contract/arena.rs",
    WORKER + "verify.rs", WORKER + "workspace.rs",
    BALLOT + "framing.rs", BALLOT + "ballot.rs", BALLOT + "context.rs",
)
# Review refusal ownership, Display literals, worker routing and allocation
# policy on any change. The two macro package checks are independent of
# unrelated workspace packages moving in Cargo.lock.
REVIEWED = "a3c43dc02a7d63441d2e6424f410ce83a4bb2d0dde69dc5ff85773de2344debd"
DISPLAY_PACKAGES = {
    "thiserror": "09e52cb86a36cede5cb101bf8908837b3e4c6e5e59fe7fd85c23fb56200d189e",
    "thiserror-impl": "fe5197923287db20a58125f0bc85c062f7f2c892de97b18c356f9efb14b28524",
}
HEADER_PREFIX = "`Enc` frame header is not the pinned canonical layout: "
CODEC_PREFIX = "Norito canonical codec failed: "
HEADER_ERRORS = {
    "short": "shorter than the header",
    "magic": "magic is not `NRT0`",
    "version": "version is not 0.0",
    "schema": "schema identity is not the value's type",
    "compression": "payload is compressed",
    "flags": "layout flags are neither 0x02 nor 0x00",
}
LAYOUT_ERROR = "Norito's canonical layout is no longer COMPACT_LEN"
CODEC_ERRORS = {
    "InvalidMagic": "invalid magic header",
    "LengthMismatch": "length mismatch",
    "ChecksumMismatch": "checksum mismatch",
    "SchemaMismatch": "schema mismatch",
    "MissingPayloadContext": "missing payload context",
    "MissingLayoutFlags": "missing layout flags",
    "NonCanonicalEncoding": "non-canonical encoding",
    "InvalidUtf8": "invalid utf8",
    "InvalidNonZero": "non-zero value expected",
}
# Bound each substitution independently. ScopedDecodeResourceError forwards
# Display to DecodeResourceError, which formats the corresponding Error.
# Include protocol refusals here only when into_local_refusal returned Err.
NUMERIC_ERRORS = {
    "UnsupportedVersion": "unsupported version {found} (expected {expected})",
    "UnsupportedMinorVersion": "unsupported minor version {found:#04x} (supported mask {supported:#04x})",
    "DecodeFlagsMismatch": "decode flags mismatch (header={header_flags:#04x}, active={active_flags:#04x})",
    "ArchiveLengthExceeded": "archive length {length} exceeds limit {limit}",
    "SequenceLengthExceeded": "sequence length {length} exceeds decode limit {limit}",
    "FieldLengthExceeded": "field length {length} exceeds decode limit {limit}",
    "TotalElementsExceeded": "cumulative element count {attempted} exceeds decode limit {limit}",
    "TotalAllocationExceeded": "cumulative allocation {attempted} bytes exceeds decode limit {limit}",
    "AllocationFailed": "failed to allocate {bytes} bytes while decoding",
}


def source_inventory(repo: Path) -> dict:
    """Bind reviewed sources and both Display macro edges for these two enums."""
    files = {path: hashlib.sha256((repo / path).read_bytes()).hexdigest() for path in SOURCES}
    aggregate = hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    if aggregate != REVIEWED:
        raise ValueError("diagnostic source changed")
    with (repo / "Cargo.lock").open("rb") as stream:
        packages = tomllib.load(stream)["package"]
    for name, checksum in DISPLAY_PACKAGES.items():
        matches = [p for p in packages if p["name"] == name and p["version"] == "2.0.21"]
        if len(matches) != 1 or matches[0].get("checksum") != checksum:
            raise ValueError("diagnostic Display package changed")
    for name in ("iroha_data_model", "norito", "thiserror"):
        selected = [p for p in packages if p["name"] == name and (name != "thiserror" or p["version"] == "2.0.21")]
        dep = "thiserror-impl" if name == "thiserror" else "thiserror"
        if len(selected) != 1 or [d for d in selected[0]["dependencies"] if d.split()[0] == dep] != [dep + " 2.0.21"]:
            raise ValueError("diagnostic Display dependency changed")
    return {"files": files, "aggregate_sha256": aggregate, "thiserror_2_0_21": DISPLAY_PACKAGES.copy()}


def string_requests(length: int) -> list[int]:
    """Upper bounds for one String's requests, starting with its last.

    The default SpecToString implementation starts empty. In alloc/string.rs
    (Rust 1.99.1, lines 2947–2954 and 3379–3389), write_str and write_char
    append. From nonzero capacity C a growth requires length above C and
    reserves max(2*C, required, 8). Every request is therefore at most
    max(2*length, 8). Walking backwards halves that ceiling until it is
    smaller than the minimum nonzero capacity. This works for every split
    of the Display output into chunks, including one single write.
    """
    if type(length) is not int or length <= 0:
        raise ValueError("expected positive diagnostic byte length")
    capacity = max(2 * length, 8)
    requests = []
    while capacity >= 8:
        requests.append(capacity)
        capacity //= 2
    return requests


def storage(*texts: str) -> dict:
    """Construct strings in order and keep each result alive for subsequent formatting."""
    lengths = [len(text.encode("utf-8")) for text in texts]
    retained, cumulative = [], []
    peak_requested = peak_buddy = peak_owners = 0
    for length in lengths:
        requests = string_requests(length)
        # The old buffer and its replacement may overlap. At most these
        # two remain live for this string. Round the two layouts separately.
        live = retained + requests[:2]
        peak_requested = max(peak_requested, sum(live))
        peak_buddy = max(peak_buddy, sum(block_bytes(size, 1) for size in live))
        peak_owners = max(peak_owners, len(live))
        retained.append(requests[0])
        cumulative.extend(requests)
    return {
        "formatted_bytes_in_order": lengths,
        "peak_requested_bytes_upper": peak_requested,
        "peak_buddy_bytes_upper": peak_buddy,
        "peak_buffers_upper": peak_owners,
        "allocation_requests_upper": len(cumulative),
        "cumulative_requested_bytes_upper": sum(cumulative),
        "cumulative_buddy_bytes_upper": sum(block_bytes(size, 1) for size in cumulative),
    }


def report(repo: Path = ROOT) -> dict:
    """Separate ordinary envelope rejection, local refusal and unavailable context."""
    # check_block_ballot_v1 stringifies the envelope failure only after
    # matching DecodeUnavailable. cold() discards the context error. The
    # selected Norito variants contain no preexisting String, but
    # codec() owns the inner text while Malformed.reason is constructed.
    sources = source_inventory(repo)
    u64 = (1 << 64) - 1
    numeric = {name: template.format(found=255, expected=255, supported=255,
                                     header_flags=255, active_flags=255, length=u64,
                                     limit=u64, attempted=u64, bytes=u64)
               for name, template in NUMERIC_ERRORS.items()}
    return {
        "schema": "parliament-ballot-diagnostic-storage-v1",
        "sources": sources,
        "envelope": {
            "header": {name: storage(HEADER_PREFIX + text) for name, text in HEADER_ERRORS.items()},
            "layout_configuration": storage(HEADER_PREFIX + LAYOUT_ERROR),
            "codec": {name: storage(text, CODEC_PREFIX + text) for name, text in CODEC_ERRORS.items()},
            "numeric_codec_max": {name: storage(text, CODEC_PREFIX + text) for name, text in numeric.items()},
            "decode_unavailable": storage(),
        },
        "context": {
            "header": storage(), "layout_configuration": storage(),
            "codec": {name: storage(text) for name, text in CODEC_ERRORS.items()},
            "numeric_codec_max": {name: storage(text) for name, text in numeric.items()},
            "decode_unavailable": storage(),
        },
        "assumptions": [
            "Rust 1.99.1 default ToString and append-only String with RawVec<u8> growth from empty.",
            "The reviewed Display text is emitted normally without padding or custom formatting.",
            "The numeric alternatives use maximum-width u8 and u64 fields only after local refusal classification.",
            "The worker routes each successful buffer allocation through the reviewed buddy allocator.",
        ],
        "exclusions": [
            "Only the named diagnostic buffers are counted. Zero buffers does not imply zero decode work.",
            "Other codec variants, dynamic messages, formatting internals, unwind, allocator internals, "
            "native storage and allocations retained outside these diagnostic buffers are excluded.",
            "These alternatives are conditional. They give no reachability or occupied-prefix guarantee.",
        ],
        "complete_allocation_coverage": False, "complete_workspace_certificate": False,
        "worker_executed": False, "independent_review": False,
        "profile_qualified": False, "production_qualified": False,
    }


def main(argv: list[str] | None = None) -> int:
    """Print the partial inventory or write a new receipt, refusing a complete certificate."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--require-complete", action="store_true")
    args = parser.parse_args(argv)
    try:
        encoded = json.dumps(report(), indent=2, sort_keys=True) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as stream:
                stream.write(encoded)
        else:
            sys.stdout.write(encoded)
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(f"diagnostic accounting unavailable: {error}", file=sys.stderr)
        return 2
    return 1 if args.require_complete else 0


if __name__ == "__main__":
    raise SystemExit(main())
