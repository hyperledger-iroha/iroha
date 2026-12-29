#!/usr/bin/env python3
"""Bound diagnostic String storage on specific V1 canonical worker failures.

Python 3.11+, standard library only. Run from the checkout. --output accepts
a new file. --workers DIR adds the finished canonical workers and the evidence of
their runs. --require-complete fails while an obligation of the workspace term is
open, and always without them. No build, worker execution or production
qualification is performed.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import sys
import tomllib

if __package__:
    from . import parliament_ballot_context_owners as context_owners
    from . import parliament_ballot_workspace_accounting as workspace
    from .parliament_ballot_arena_model import block_bytes
else:
    import parliament_ballot_context_owners as context_owners
    import parliament_ballot_workspace_accounting as workspace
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
REVIEWED = "8d0c29539fd9959e2108ca22345173e6ec05db9543dbf159e21ee938b61bcb44"
# The original inventory binds the conversion and rejection sites. Bind
# the additional Message(String) producers and the policy path separately.
MESSAGE_SOURCES = (
    "crates/norito/src/core/prepaid_validation.rs",
    "crates/norito_derive/src/binary_decode.rs", "crates/norito_derive/src/lib.rs",
    "crates/iroha_primitives/src/bigint.rs", "crates/iroha_primitives/src/numeric.rs",
    "crates/iroha_data_model/src/governance/types.rs", BALLOT + "policy.rs",
    "crates/iroha_data_model/src/parameter/parliament_lifecycle.rs",
)
MESSAGE_REVIEWED = "1c3facf1c46d4d26252ea2e84b54ada3352c186256a2134c4a1996a04ef10d70"
NETWORK_INPUTS = {
    "crates/iroha_data_model/src/id.rs": "a12fbe3a0c552e309eca4823f91b031e757ce547740d193b6adf991e96c66267",
    "crates/iroha_crypto/src/hash.rs": "100cf531cbfe90c172d166f9624f1a59548153fd43f76a87fdd6aceafc7e390e",
}
REFUSAL_INPUTS = {
    "crates/norito/src/core/budget_scope.rs": "e45eae078352932939a099151f0fc4f290463deecb8a7c44b0aa082a6999460a",
    "crates/iroha_parliament_ballot/src/ballot.rs": "0e207b40b1c5cb5d8bdbab599d902ecdc6c42bee9dac582735dba4b129d4bfd6",
    "scripts/parliament_ballot_workspace_accounting.py": "1383de2baf9eb109afde329e8485705e0ad229b84eb79b53a6dea96bb72d7f06",
}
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
# InvalidValue borrows its context from the decoder. Only this static
# substitution has been traced from both network_id fields.
NETWORK_MARKER_ERROR = "invalid hash lsb"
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
# The choice and the frozen context's role enums use the same derived
# discriminant error. Only the context decodes the citizenship bond.
ENUM_MESSAGE = "InvalidEnumDiscriminant"
LITERAL_MESSAGES = {
    ENUM_MESSAGE: "invalid enum discriminant",
    "BigIntLengthOverflow": "length overflow",
    "BigIntBufferTooShort": "buffer too short",
    "BigIntInvalid": "invalid bigint",
}
BIGINT_NONCANONICAL = "Two's-complement byte representation is not minimal"
FORMATTED_MESSAGES = {
    "MantissaTooLarge": ("invalid numeric: ", "Mantissa exceeds allowed range"),
    "ScaleTooLarge": ("invalid numeric: ", "Scale exceeds allowed range"),
    "NonCanonical": ("invalid numeric: ", "Decimal is not in its unique canonical representation"),
    # The archived Quantity::try_deserialize path adds this prefix. A
    # direct Quantity::decode_from_slice has different diagnostic text.
    "NegativeQuantity": ("invalid quantity: ", "Quantity cannot be negative"),
}


def source_inventory(repo: Path) -> dict:
    """Bind reviewed sources and the Display macro edges for each producer."""
    files = {path: hashlib.sha256((repo / path).read_bytes()).hexdigest() for path in SOURCES}
    aggregate = hashlib.sha256(json.dumps(files, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    if aggregate != REVIEWED:
        raise ValueError("diagnostic source changed")
    messages = {path: hashlib.sha256((repo / path).read_bytes()).hexdigest() for path in MESSAGE_SOURCES}
    message_digest = hashlib.sha256(json.dumps(messages, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
    if message_digest != MESSAGE_REVIEWED:
        raise ValueError("diagnostic message source changed")
    for name, expected in NETWORK_INPUTS.items():
        if hashlib.sha256((repo / name).read_bytes()).hexdigest() != expected:
            raise ValueError("network marker source changed")
    for name, expected in REFUSAL_INPUTS.items():
        if hashlib.sha256((repo / name).read_bytes()).hexdigest() != expected:
            raise ValueError("refusal source changed")
    with (repo / "Cargo.lock").open("rb") as stream:
        packages = tomllib.load(stream)["package"]
    for name, checksum in DISPLAY_PACKAGES.items():
        matches = [p for p in packages if p["name"] == name and p["version"] == "2.0.21"]
        if len(matches) != 1 or matches[0].get("checksum") != checksum:
            raise ValueError("diagnostic Display package changed")
    for name in ("iroha_data_model", "iroha_primitives", "norito", "thiserror"):
        selected = [p for p in packages if p["name"] == name and (name != "thiserror" or p["version"] == "2.0.21")]
        dep = "thiserror-impl" if name == "thiserror" else "thiserror"
        if len(selected) != 1 or [d for d in selected[0]["dependencies"] if d.split()[0] == dep] != [dep + " 2.0.21"]:
            raise ValueError("diagnostic Display dependency changed")
    return {"files": files, "aggregate_sha256": aggregate, "thiserror_2_0_21": DISPLAY_PACKAGES.copy(),
            "message_files": messages, "message_sha256": message_digest,
            "network_files": NETWORK_INPUTS.copy(), "refusal_files": REFUSAL_INPUTS.copy()}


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
    return _buffer_totals(lengths, [string_requests(n) for n in lengths], consume_previous=False)


def _buffer_totals(lengths: list[int], buffers: list[list[int]], *, consume_previous: bool) -> dict:
    """Charge growth against all retained owners, then retire consumed inputs."""
    retained, cumulative = [], []
    peak_requested = peak_buddy = peak_owners = 0
    for requests in buffers:
        # The old buffer and its replacement may overlap. At most these
        # two remain live for this string. Round the two layouts separately.
        live = retained + requests[:2]
        peak_requested = max(peak_requested, sum(live))
        peak_buddy = max(peak_buddy, sum(block_bytes(size, 1) for size in live))
        peak_owners = max(peak_owners, len(live))
        if consume_previous:
            retained.clear()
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


def message_storage(name: str, *, envelope: bool) -> dict:
    """Charge the original Norito message, its codec copy and any rejection.

    The message lives through codec(error.error()). Its owner drops when
    the map_err closure returns. The block checker later formats only
    the retained codec error. A context failure ends before that step.
    """
    if envelope and name != ENUM_MESSAGE:
        raise ValueError("the ballot envelope has no numeric bond")
    if name in LITERAL_MESSAGES:
        text = LITERAL_MESSAGES[name]
        # From<&str> uses str::to_owned and one exact byte-slice copy.
        original = [len(text.encode())]
    elif name == "BigIntNonCanonical":
        text = BIGINT_NONCANONICAL
        original = string_requests(len(text.encode()))
    elif name in FORMATTED_MESSAGES:
        prefix, detail = FORMATTED_MESSAGES[name]
        text = prefix + detail
        # Rust 1.99.1 alloc/fmt.rs:651–661 and core/fmt/mod.rs:754–805.
        # Each format! starts with a literal and has just one placeholder.
        # Its initial capacity is twice the literal width. Growth at least
        # doubles capacity, so the backwards sequence ends at that floor.
        # A compiler-folded literal needs just its final length.
        initial = 2 * len(prefix.encode())
        if not 8 <= initial <= len(text.encode()):
            raise ValueError("unreviewed diagnostic format capacity")
        original = [n for n in string_requests(len(text.encode())) if n >= initial]
    else:
        raise ValueError("unknown diagnostic message")
    size = len(text.encode())
    lengths = [size, size]
    if envelope:
        lengths.append(len((CODEC_PREFIX + text).encode()))
    buffers = [original, *(string_requests(n) for n in lengths[1:])]
    return _buffer_totals(lengths, buffers, consume_previous=True)


def decode_failure_placement(phases: dict, records: dict) -> dict:
    """Compose each terminal decode error with raw, prevalidation owners.

    Keep every buffer charged by the failing decode live through reporting.
    A rejection never proceeds to the next phase. In particular, context
    and envelope errors cannot overlap each other or the proof backend.
    The normal phase model already covers every preceding successful step.
    """
    bins = phases["alternative_bin_bound"]
    width = bins["bin_bytes"]
    slots = bins["prefix_bytes"] // width
    context = context_owners.refine(phases)
    results = {}
    for stage in ("context", "envelope"):
        phase = (context if stage == "context" else phases["phases"]["envelope_decode"])["including_prevalidation"]
        # Allocator and archive refusals carry integers inline. Moving
        # ScopedDecodeResourceError retains one BudgetFamily, sharing the
        # original Owned Arc already included by the two counter charges.
        # into_local_refusal and the wrappers do not box or format it.
        if records[stage]["decode_unavailable"] != storage():
            raise ValueError("local refusal unexpectedly formatted")
        alternatives = []
        for group, row in records[stage].items():
            if group == "decode_unavailable":
                continue
            alternatives.extend([row] if "peak_buffers_upper" in row else row.values())
        buffers = max(r["peak_buffers_upper"] for r in alternatives)
        buddy = max(r["peak_buddy_bytes_upper"] for r in alternatives)
        requested = max(r["peak_requested_bytes_upper"] for r in alternatives)
        # Even the aggregate live diagnostic size fits a single bin. We
        # still charge a separate bin for each potentially scattered owner.
        if buddy > width:
            raise ValueError("diagnostic storage exceeds one frontend bin")
        simultaneous = phase["simultaneous_owner_count_upper"] + buffers
        if simultaneous > slots:
            raise ValueError("insufficient frontend bins during rejection")
        results[stage] = {
            "alternatives": len(alternatives),
            "requested_upper_bytes": phase["requested_upper_bytes"] + requested,
            "buddy_upper_bytes": phase["buddy_upper_bytes"] + buddy,
            "simultaneous_owner_count_upper": simultaneous,
            "additional_live_bins_available_at_failure": slots - simultaneous,
        }
    # The failed stages above replace an ordinary prefix. Do not sum the
    # two rejections or carry their diagnostics into successful verification.
    count_key = "simultaneous_owner_count_upper"
    peak = max(
        max(row[count_key] for row in results.values()),
        max(stage["including_prevalidation"][count_key] for stage in phases["phases"].values()),
    )
    if peak > slots:
        raise ValueError("insufficient frontend bins on ordinary path")
    return {
        "stages": results, "bin_bytes": width, "prefix_bytes": bins["prefix_bytes"],
        "including_ordinary_phases": {
            "named_simultaneous_owners_upper": peak,
            "additional_live_bins_available": slots - peak,
        },
        "context_owners": context,
        "premise": bins["premise"],
        "typed_local_refusal": {
            "additional_heap_requests": 0, "existing_counter_owners_retained_upper": 1,
            "scope": "Moving the ordinary worker refusal after classification. "
                     "Excludes prepared or external scopes, constructing the original error and stack storage.",
        },
        "all_inputs_proved": False,
    }


def report(repo: Path = ROOT) -> dict:
    """Separate ordinary envelope rejection, local refusal and unavailable context."""
    # check_block_ballot_v1 stringifies the envelope failure only after
    # matching DecodeUnavailable. cold() discards the context error. The
    # fixed and numeric variants contain no preexisting String. The
    # owned_messages alternatives count the original producer separately.
    sources = source_inventory(repo)
    u64 = (1 << 64) - 1
    numeric = {name: template.format(found=255, expected=255, supported=255,
                                     header_flags=255, active_flags=255, length=u64,
                                     limit=u64, attempted=u64, bytes=u64)
               for name, template in NUMERIC_ERRORS.items()}
    result = {
        "schema": "parliament-ballot-diagnostic-storage-v1",
        "sources": sources,
        "envelope": {
            "header": {name: storage(HEADER_PREFIX + text) for name, text in HEADER_ERRORS.items()},
            "layout_configuration": storage(HEADER_PREFIX + LAYOUT_ERROR),
            "invalid_network_marker": storage(NETWORK_MARKER_ERROR, CODEC_PREFIX + NETWORK_MARKER_ERROR),
            "codec": {name: storage(text, CODEC_PREFIX + text) for name, text in CODEC_ERRORS.items()},
            "numeric_codec_max": {name: storage(text, CODEC_PREFIX + text) for name, text in numeric.items()},
            "owned_messages": {ENUM_MESSAGE: message_storage(ENUM_MESSAGE, envelope=True)},
            "decode_unavailable": storage(),
        },
        "context": {
            "header": storage(), "layout_configuration": storage(),
            "invalid_network_marker": storage(NETWORK_MARKER_ERROR),
            "codec": {name: storage(text) for name, text in CODEC_ERRORS.items()},
            "numeric_codec_max": {name: storage(text) for name, text in numeric.items()},
            "owned_messages": {name: message_storage(name, envelope=False)
                               for name in (*LITERAL_MESSAGES, "BigIntNonCanonical", *FORMATTED_MESSAGES)},
            "decode_unavailable": storage(),
        },
        "assumptions": [
            "Rust 1.99.1 default ToString and append-only String with RawVec<u8> growth from empty.",
            "The reviewed Display text is emitted normally without padding or custom formatting.",
            "Ordinary archived field decoding outside prepaid validation. A literal uses one exact copy. "
            "A prefixed format! starts at twice its literal width or folds to one literal.",
            "The numeric alternatives use maximum-width u8 and u64 fields only after local refusal classification.",
            "The worker routes each successful buffer allocation through the reviewed buddy allocator.",
        ],
        "exclusions": [
            "Only the named diagnostic buffers are counted. Zero buffers does not imply zero decode work.",
            "Other codec variants, unlisted dynamic messages, formatting internals, unwind, allocator internals, "
            "native storage and allocations retained outside these diagnostic buffers are excluded.",
            "These alternatives are conditional. They give no reachability or occupied-prefix guarantee.",
        ],
        "complete_allocation_coverage": False, "complete_workspace_certificate": False,
        "worker_executed": False, "independent_review": False,
        "profile_qualified": False, "production_qualified": False,
    }
    result["sources"].update(context_owners.source_inventory(repo))
    phases = workspace.canonical_phases(workspace.typed_retained(repo), workspace.wire.report(repo))
    result["failure_placement"] = decode_failure_placement(phases, result)
    return result


def main(argv: list[str] | None = None) -> int:
    """Print the inventory or write a new receipt. Only finished workers can complete it."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workers", type=Path, help="evidence directory of parliament_ballot_worker_obligations.py")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--require-complete", action="store_true")
    args = parser.parse_args(argv)
    try:
        result = report()
        result.update(context_owners.workspace_certificate(args.workers))
        encoded = json.dumps(result, indent=2, sort_keys=True) + "\n"
        if args.output:
            with args.output.open("x", encoding="utf-8") as stream:
                stream.write(encoded)
        else:
            sys.stdout.write(encoded)
    except (OSError, KeyError, TypeError, ValueError) as error:
        print(f"diagnostic accounting unavailable: {error}", file=sys.stderr)
        return 2
    return int(args.require_complete and not result["complete_workspace_certificate"])


if __name__ == "__main__":
    raise SystemExit(main())
