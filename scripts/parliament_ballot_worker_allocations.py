#!/usr/bin/env python3
"""List every heap request of the canonical ballot worker, for every admitted shape.

Prerequisites: Python 3.11+ and the reviewed repository sources. Nothing is built
or run and no file is written. The standard output is one JSON report.

`requests` follows the source from the two input copies to the boxed result and
returns the exact sequence of requested layouts. A shape is the number of sealed
seats, the number of required bodies, and the encoded and native width of the
frozen bond. No other field of a valid input has a variable size, and no secret,
hidden position or proof byte selects a request. The worker's journal holds the
sequence that the compiled program made, so the two can be compared request by
request (`parliament_ballot_worker_obligations.py`).

The buddy arena coalesces released blocks. Cumulative rounded bytes, peak live
bytes and the occupied prefix are distinct. The prefix bound below allows a
whole aligned block after every earlier request, even one already released.

    parliament_ballot_worker_allocations.py
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

if __package__:
    from . import parliament_ballot_arena_backend as backend
    from .parliament_ballot_arena_model import block_bytes
    from . import parliament_ballot_envelope_accounting as wire
else:
    import parliament_ballot_arena_backend as backend
    from parliament_ballot_arena_model import block_bytes
    import parliament_ballot_envelope_accounting as wire

ROOT = Path(__file__).resolve().parents[1]
GRAIN = 64  # Every buddy block starts and ends on this multiple.
SEATS, BODIES, BOND = range(3, 1001), range(2, 11), range(1, 18)
# Requests of the worker by the point at which a checked input leaves it.
BEFORE_STAMP = ("envelope_network", "envelope_scope", "envelope_profile")
STAGES = ("context_network", "list_digest", *BEFORE_STAMP, "stamp", "proof", "complete")
# Sizes and alignments of compiled types. The journal of the finished worker must
# contain the same values, so a layout change is refused and not assumed.
HOOK_ARC = (32, 8)          # two counts and one boxed trait object
FORWARDING_HOOK = (8, 8)    # one Arc
DECODE_HOOK = (16, 8)       # the previous boxed hook
COUNTERS = (40, 8)          # two counts and three u64
SPAN = 16                   # two offsets
BODY = 6                    # two one-byte enums and two u16
SCOPED_CONTEXT = (1216, 8)
VALID_BALLOT = (448, 8)
ENVELOPE, AUTHORIZATION = 233_455, 233_418  # Fixed frame widths, checked by `report`.
Request = tuple[str, int, int]


def grown(name: str, parts: tuple[int, ...], **options: int) -> list[Request]:
    """Requests of a vector that grows while `parts` are appended."""
    events, _, _ = backend.vec_trace(parts, name, name, **options)
    return [(name, event["size"], event["align"]) for event in events if event["op"] == "alloc"]


def profile() -> list[Request]:
    """`Profile::new`: the table digest and the descriptor frame."""
    return [("profile", event["size"], event["align"]) for event in backend.profile_trace("candidate")
            if event["op"] == "alloc"]


def verifier(seats: int) -> list[Request]:
    """`proof::verify` of the candidate row, in source order."""
    return [(event["id"].partition(".")[2], event["size"], event["align"])
            for event in backend.backend_trace("candidate", "vote", seats) if event["op"] == "alloc"]


def requests(seats: int, bodies: int, bond: int, limbs: int, stage: str = "complete") -> list[Request]:
    """Every request of one input that is valid up to `stage`, in order."""
    if stage not in STAGES or limbs not in bond_limbs(bond):
        raise ValueError("unknown stage or impossible bond width")
    roster = 128 * seats
    context = wire.context_bytes(seats, bodies, bond)
    body = wire.HEADER + wire._record(32, wire.HASH_ID, wire.HASH_ID, 4)
    policy = policy_bytes(bodies, bond)
    digits = [("bond", 8 * limbs, 8)] if limbs > 1 else []
    # is_integral_bond compares with u128::MAX, which has two limbs.
    validated = [("bond.limit", 16, 8)]
    opaque = [("scope.input", wire.HEADER + width, 1) for width in (32, wire.HASH_ID, wire.HASH_ID) for _ in range(2)]
    # SequenceHeader::plan and DecodeCollection::reserve_output both use
    # try_reserve from empty. Rust 1.99.1 raises capacities below four for
    # these element widths, unlike try_reserve_exact.
    seat_capacity, body_capacity = max(4, seats), max(4, bodies)
    found = [
        ("envelope", ENVELOPE, 1), ("context", context, 1),
        ("hook", *HOOK_ARC), ("hook.forwarding", *FORWARDING_HOOK),
        # AuthenticatedBallotContextV1::decode_canonical_bounded
        ("decode.counters", *COUNTERS), ("decode.counters", *COUNTERS), ("decode.hook", *DECODE_HOOK),
        ("commitments.spans", SPAN * seat_capacity, 8), ("commitments", 128 * seat_capacity, 1),
        ("bodies.spans", SPAN * body_capacity, 8), ("bodies", BODY * body_capacity, 2), *digits, *validated,
    ]
    if stage == "context_network":
        return found
    # ScopedBallotContextV1::new checks the list before encoding the policy.
    # This prefix describes the isolated digest mutation, not every possible
    # structural or derived-field failure reported as context_check.
    found += [
        *profile(), *validated, ("body", body, 1), ("body", body, 1),
        ("sealed_list", roster, 1), ("proof_list", roster, 1), ("list.concat", roster, 1),
    ]
    if stage == "list_digest":
        return found
    found += [
        ("policy", policy, 1), *opaque, ("context.encoded", context, 1), ("scoped_context", *SCOPED_CONTEXT),
        # check_block_ballot_v1
        ("decode.counters", *COUNTERS), ("decode.counters", *COUNTERS), ("proof", wire.PROOF, 1),
    ]
    if stage in BEFORE_STAMP:
        return found
    found += [
        ("authorization.proof", wire.PROOF, 1), ("authorization", AUTHORIZATION, 1),
        ("stamp.prefixes", 8, 1), ("stamp.prefixes", 8, 1),
    ]
    if stage == "stamp":
        return found
    # vote_statement_v1 and vote::verify
    fields = (64, 64, 64, 2, roster, 128, 64, 1, 64)
    frame = (2, len(b"PARL/MU/VOTE/v1"), 2) + tuple(n for width in fields for n in (4, width))
    found += [
        ("list.concat", roster, 1), ("statement.list", roster, 1), ("list.concat", roster, 1), *profile(),
        ("list.concat", roster, 1), ("public.list", roster, 1), ("list.concat", roster, 1),
        *grown("vote.frame", frame), *verifier(seats),
    ]
    if stage == "complete":
        found += [("envelope.prefixes", 4, 1), ("valid", *VALID_BALLOT)]
    return found


def policy_bytes(bodies: int, bond: int) -> int:
    """Encoded frame of the frozen policy alone."""
    one, two = (wire.context_bytes(seats, bodies, bond) for seats in (3, 4))
    if two - one != wire._field(128):
        raise ValueError("context width is not linear in the list")
    fixed = wire._record(wire._record(32, wire.HASH_ID, wire.HASH_ID, 4), 64, 64, 64, 2, 8 + 3 * wire._field(128), 64, 64)
    embedded = one - wire.HEADER - fixed
    width = next(n for n in range(embedded) if wire._field(n) == embedded)
    return wire.HEADER + width


def bond_limbs(bond: int) -> tuple[int, ...]:
    """Native limbs of a positive bond with a minimal signed encoding of `bond` bytes."""
    if bond not in BOND:
        raise ValueError("bond has 1 to 17 encoded bytes")
    # Nine bytes hold 64 to 71 significant bits. Seventeen hold exactly 128.
    return (1,) if bond < 9 else (1, 2) if bond == 9 else (2,)


def occupied(found: list[Request]) -> int:
    """Cumulative buddy bytes, including fragmentation within every allocation."""
    if any(align > GRAIN for _, _, align in found):
        raise ValueError("request needs separate alignment padding")
    if any(size < 1 for _, size, _ in found):
        raise ValueError("invalid request size for buddy padding")
    return sum(block_bytes(size, align) for _, size, align in found)


def prefix_bound(found: list[Request]) -> int:
    """Bound leftmost placement even if no preceding request is ever released.

    An aligned free block is available beyond the previous upper end. Coalescing
    and left-first descent can only improve on that position. The result proves
    sufficiency only if it fits the mapping and quota. No specific free order or
    assumption that the cumulative requested bytes form a packed prefix is needed.
    """
    end = 0
    for _, size, align in found:
        block = block_bytes(size, align)
        end = -(-end // block) * block + block
    return end


def maximum() -> dict:
    """Evaluate every seat count at the componentwise largest policy.

    Bodies and bond only increase the context and policy widths, two capacities
    and the optional second-limb allocation. Their maximum therefore dominates
    all policies for each seat count. Rounding and alignment are monotone for
    power-of-two blocks. Vector growth with the seat count is evaluated directly.
    """
    totals, ends = [], []
    for seats in SEATS:
        shape = (seats, BODIES[-1], BOND[-1], 2)
        layouts = requests(*shape)
        totals.append((occupied(layouts), shape))
        ends.append(prefix_bound(layouts))
    total, shape = max(totals)
    return {"bytes": total, "prefix_upper_bytes": max(ends),
            "shape": dict(zip(("seats", "bodies", "bond_bytes", "bond_limbs"), shape))}


def report(repo: Path = ROOT) -> dict:
    """Refuse unreviewed source, then return the bound and one example."""
    widths = wire.report(repo)
    if (widths["envelope_bytes"], widths["authorization_bytes"]) != (ENVELOPE, AUTHORIZATION):
        raise ValueError("fixed envelope widths changed")
    backend.source_inventory(repo)
    largest = requests(1000, 10, 17, 2)
    return {"schema": "parliament-ballot-worker-allocations-v1", "maximum": maximum(),
            "requests_of_the_largest_input": len(largest),
            "sequence_of_the_largest_input": [list(row) for row in largest], "profile_qualified": False}


def main(argv: list[str] | None = None) -> int:
    """Print the report."""
    argparse.ArgumentParser(description=__doc__,
                            formatter_class=argparse.RawDescriptionHelpFormatter).parse_args(argv)
    print(json.dumps(report(), indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
