"""Cold verification storage, buddy placement and provider lifetimes.

The reservation is unconditional after successful mapping. Completion inside
it is a separate claim. In particular, a live byte peak does not locate the
last occupied block, and a stack mapping is not a stack depth proof.
"""

from __future__ import annotations

import hashlib
from pathlib import Path

if __package__:
    from . import parliament_ballot_arena_backend as backend
    from .parliament_ballot_arena_model import Buddy, HEAP_BYTES, MIN_BLOCK, block_bytes
else:
    import parliament_ballot_arena_backend as backend
    from parliament_ballot_arena_model import Buddy, HEAP_BYTES, MIN_BLOCK, block_bytes

WORKER = "crates/iroha_parliament_ballot/examples/canonical_resource_probe/"
PROOF = "crates/iroha_parliament_ballot_proof/examples/"
FILES = (
    "scripts/parliament_ballot_arena_backend.py", "scripts/parliament_ballot_arena_model.py",
    "scripts/parliament_ballot_memory_supervisor.py",
    "scripts/check_parliament_ballot_canonical_resources.py",
    WORKER[:-1] + ".rs", *(WORKER + name + ".rs" for name in
                           ("cli", "hook_scope", "verify", "workspace", "budget", "staging")),
    PROOF + "resource_contract/arena.rs", PROOF + "resource_contract/native.rs",
    PROOF + "memory_entry/fatal.rs",
)
# Recheck the native layout, routing interval, exit semantics and allocator
# placement policy before accepting different worker or trace sources.
REVIEWED = "5d5aefd61c56406feeaba430eb6ccd238ae5341f5e2c32f1c28a60ef38c26cd0"
CONTROL = 64 << 10
FATAL_HEADER_BYTES = 4 * 8  # memory_entry/fatal.rs::Control and supervisor HEADER (=4Q)
LIMIT = 64 << 20


def source_digest(repo: Path) -> str:
    """Bind the workers and models separately from the proof crate inventory."""
    digest = hashlib.sha256()
    for name in FILES:
        digest.update(name.encode() + b"\0" + hashlib.sha256((repo / name).read_bytes()).digest())
    return digest.hexdigest()


def partition(page: int) -> dict:
    """Charge all mapped storage once, including fragmentation and fatal reporting."""
    if type(page) is not int or not FATAL_HEADER_BYTES <= page <= CONTROL or page & (page - 1):
        raise ValueError("unsupported native page size")
    parts = {"heap": HEAP_BYTES, "metadata": 1 << 20, "control": CONTROL,
             "stack": 8 << 20, "guards": 2 * page, "fatal": page}
    total = sum(parts.values())
    tree = 2 * (HEAP_BYTES // MIN_BLOCK) - 1
    if total > LIMIT or tree > parts["metadata"] or any(n % page for n in parts.values()):
        raise ValueError("invalid native workspace partition")
    return {"page_bytes": page, "partitions": parts, "workspace_reserved_bytes": total,
            "unassigned_bytes": LIMIT - total, "tree_bytes_inside_metadata": tree,
            "allocator_control_cap": 4096, "request_control_cap": CONTROL - 4096,
            "max_tree_descent_edges": (HEAP_BYTES // MIN_BLOCK).bit_length() - 1}


class _InsufficientSuffix(ValueError):
    """The placement inequality runs past the heap, leaving the trace inconclusive."""


def placement(events: list[dict], prefix: int) -> dict:
    """Bound every leftmost allocation given an arbitrary retained prefix.

    If all live blocks end by H, the first B-aligned block starting at or
    above H is free. Eager coalescing makes it available, so leftmost placement
    ends no later than round_up(H,B)+B. Keep this inequality per owner and
    remove it only on release. This covers holes, overlapping reallocations and
    early exits followed by allocation-free cleanup. It needs no assumption
    that the retained prefix is packed, aligned to B or reachable by a trace.
    """
    if type(prefix) is not int or not 0 <= prefix <= HEAP_BYTES:
        raise ValueError("invalid retained prefix")
    ends = {}
    high = prefix
    providers = 0
    for event in events:
        repeat = event["op"] == "repeat_restoring"
        if repeat:
            body = event["body"]
            if (len(body) != 2 or body[0]["op"] != "alloc" or body[1]["op"] != "free"
                    or body[0]["id"] != body[1]["id"] or body[0]["size"] != 960
                    or body[0]["align"] not in (8, 16)
                    or not 0 <= event["min"] <= event["max"]):
                raise ValueError("provider does not have one balanced box")
            providers += event["max"]
            event = body[0]
        name = event["id"]
        if event["op"] == "free":
            if name not in ends:
                raise ValueError("unowned release")
            del ends[name]
            continue
        if event["op"] != "alloc" or name in ends or event["align"] > 16:
            raise ValueError("unexpected backend allocation")
        block = block_bytes(event["size"], event["align"])
        bound = max(prefix, max(ends.values(), default=0))
        end = ((bound + block - 1) // block + 1) * block
        if end > HEAP_BYTES:
            raise _InsufficientSuffix("insufficient contiguous suffix for placement proof")
        high = max(high, end)
        # Each ephemeral box drops before the next iteration. Its allocation
        # cannot move other owners. Buddy.replay separately checks coalescing.
        if not repeat:
            ends[name] = end
    if ends:
        raise ValueError("backend retained owners")
    return {"retained_prefix_limit": prefix, "max_block_end_upper_bound": high,
            "provider_constructions_upper_bound": providers, "live_backend_owners_at_exit": 0}


def largest_sufficient_prefix(events: list[dict]) -> int:
    """Largest block-aligned prefix admitted by the end recurrence for this trace.

    Each owner's bound is monotone in the starting prefix. Both max and
    round-up preserve that order and a release removes the same name from
    each trace. A failed bound gives no conclusion about actual placement.
    """
    placement(events, 0)  # Refuse invalid traces and a bound that fails even at zero.
    low, high = 0, HEAP_BYTES // MIN_BLOCK
    while low < high:
        mid = (low + high + 1) // 2
        try:
            placement(events, mid * MIN_BLOCK)
        except _InsufficientSuffix:
            high = mid - 1
        else:
            low = mid
    return low * MIN_BLOCK


def report(repo: Path) -> dict:
    """Compose verified source traces and the guarded native mapping."""
    if source_digest(repo) != REVIEWED:
        raise ValueError("workspace source changed, review storage and worker lifetimes")
    sources = backend.source_inventory(repo)
    cases = []
    for row in backend.ROWS:
        for role in backend.WITNESS_BITS:
            for accel in (False, True):
                # The sole seat-dependent allocation is the product vector
                # (40*S). Both rounding and the end recurrence are monotone.
                trace = backend.backend_trace(row, role, seats=1000, accel=accel)
                heap = Buddy()
                heap.replay(trace)
                replay = heap.report()
                prefix = (20 if row == "candidate" else 8) << 20
                cases.append({"row": row, "role": role, "accel": accel,
                              "isolated_backend": replay, "with_frontend": placement(trace, prefix),
                              "largest_sufficient_prefix_bytes": largest_sufficient_prefix(trace)})
    return {
        "source_sha256": REVIEWED, "backend_source_sha256": sources["aggregate_sha256"],
        "reservation_max": partition(CONTROL), "workspace_limit": LIMIT,
        "minimum_block_bytes": MIN_BLOCK, "provider_box_bytes": 960,
        "provider_block_bytes": block_bytes(960, 16), "simultaneous_provider_boxes": 1,
        "cases": cases, "assumptions": backend.trace_assumptions()["rust_allocation_policy"],
        "canonical_vote_lifetimes": [
            "Bounded caller borrows outlive join. Admission charges both actual lengths before copying.",
            "Both owned copies survive typed decode, context construction and all verifier returns.",
            "The Arc retains the checked context, encoded context and proof list through block validity.",
            "Stamp authorization and hash temporaries end before proof verification. The envelope, "
            "its proof and the vote statement are live at backend entry.",
            "Result and error owners drop before the copies. The arena must be empty at join. "
            "The mapping remains reserved until child exit. Exhaustion exits with the original debit.",
        ],
        "placement_premises": [
            "Full heap quota and page alignment >=16. All non-backend live blocks end at or below "
            "the stated prefix throughout verification. No intervening unrelated allocations.",
            "The prefix is a sufficient condition, not a bound inferred from a nominal decoder charge. "
            "The reported per-run maximum block end can check that condition on finite inputs.",
            "The largest sufficient prefix is the last whole minimum block admitted by the recurrence. "
            "Exceeding it does not establish exhaustion. No bound on actual frontend use follows.",
            "Only the candidate vote has a canonical native worker. Registration and the comparator "
            "use a separate standalone worker. No standalone decoder cost is applied to typed inputs.",
        ],
        "native_completion_proved": False, "all_typed_prefixes_proved": False,
        "complete_workspace_certificate": False, "profile_qualified": False,
    }
