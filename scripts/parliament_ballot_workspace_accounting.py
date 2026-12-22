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
    from . import parliament_ballot_envelope_accounting as wire
    from .parliament_ballot_arena_model import Buddy, HEAP_BYTES, MIN_BLOCK, block_bytes
else:
    import parliament_ballot_arena_backend as backend
    import parliament_ballot_envelope_accounting as wire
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
REVIEWED = "10d71cdb8b114029608bed2c7de45bebdcf4e21bcf87d7b12953e8ec88c34efe"
CONTROL = 64 << 10
FATAL_HEADER_BYTES = 4 * 8  # memory_entry/fatal.rs::Control and supervisor HEADER (=4Q)
LIMIT = 64 << 20
# wire.report pins the typed model, context, stamp and validation path. The
# backend inventory includes the proof statement, public instance and list.
# Also bind the width calculations, collection reservations and bond backing.
TYPED_FILES = (
    "scripts/parliament_ballot_envelope_accounting.py",
    "crates/norito/src/core/collection.rs", "crates/norito/src/core/exact_byte_vec.rs",
    "crates/iroha_data_model/src/governance/anonymous_ballot/outcome.rs",
    "crates/iroha_data_model/src/parameter/parliament_lifecycle.rs",
    "Cargo.toml", "crates/iroha_primitives/Cargo.toml",
    *(f"vendor/num-bigint-0.5.1/src/{name}.rs"
      for name in ("big_digit", "bigint", "biguint", "bigint/convert", "biguint/convert")),
)
TYPED_REVIEWED = "dcfd424b581e12b5308abdd16ee3ceb70440e9846e27d20298b0ed92aa0be4d2"


def source_digest(repo: Path, files: tuple[str, ...] = FILES) -> str:
    """Bind the workers and models separately from the proof crate inventory."""
    digest = hashlib.sha256()
    for name in files:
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


def typed_retained(repo: Path) -> dict:
    """Heap owners crossing proof::verify on the candidate vote path.

    Only complete canonical inputs can reach this point. The worker borrows
    its two copies into cold(). One Arc holds the scoped context, and cloning
    the Arc for scope lookup retains the same allocation. Its derived list,
    VoteStatement.list and VotePublic.list have distinct storage. The stamp
    projection, descriptor and message frames have already dropped. Profile,
    namespace, mu and proof context are inline or borrowed.

    For the 64-bit target, pad each field independently to a multiple of 16.
    Under ordinary Rust field alignment and no extra padding, this upper
    bound is independent of the compiler's field order. Each nested record
    starts with a multiple of 16 available, so induction applies at every
    depth. The report records the target assumptions separately from wire
    widths. These are layout bounds, not measured sizes.
    """
    if source_digest(repo, TYPED_FILES) != TYPED_REVIEWED:
        raise ValueError("typed frontend sources changed, review retained owners")
    widths = wire.report(repo)
    scalar = 16
    vector = 32  # pointer, length, capacity
    # Quantity wraps Numeric. BigDigits is either an inline Option<u64> or
    # a Vec, plus at most a discriminant. Also charge Sign and Numeric.scale.
    quantity = max(2 * scalar, vector) + 3 * scalar
    sortition = 6 * scalar + quantity
    lifecycle = 9 * scalar
    binding = 64 + (3 + 6) * scalar  # profile, notice/window/difficulty, capacity
    policy = scalar + vector + sortition + lifecycle + binding + 8 * scalar
    body = 3 * 32 + scalar  # network, governance and election IDs, role
    arc = {
        "strong_and_weak_counts": 2 * scalar,
        "scope_and_body_id": 64 + 32,
        "authenticated_context": body + 5 * 64 + scalar + vector + policy,
        "encoded_context": vector + scalar,
        "proof_parts": 2 * 64 + vector,
    }
    # Norito reserves both decoded Vecs from empty with try_reserve.
    # RawVec's minimum capacity of four for these types is below either
    # maximum. The positive integral bond has at most two native u64 digits.
    # A one-digit BigUint can store its value inline.
    roster = 1000 * 128
    requested = {
        "owned_envelope": widths["envelope_bytes"],
        "owned_context": widths["context_max_bytes"],
        "context_commitments": roster,
        "required_bodies": 10 * 4 * scalar,  # two enums and two u16 fields per body
        "bond_digits": 2 * 8,
        "encoded_context": widths["context_max_bytes"],
        "proof_list": roster,
        "scoped_context_arc": sum(arc.values()),
        "envelope_proof_box": widths["envelope_decode"]["proof_copy_nominal_bytes"],
        "vote_statement_list": roster,
        "vote_public_concat": roster,
    }
    blocks = {name: block_bytes(size, 16) for name, size in requested.items()}
    return {
        "source_sha256": TYPED_REVIEWED, "wire_source_sha256": widths["source_sha256"],
        "scoped_context_arc_inline_upper_bytes": arc,
        "requested_upper_bytes": requested, "buddy_upper_bytes": blocks,
        "sum_requested_upper_bytes": sum(requested.values()),
        "sum_buddy_upper_bytes": sum(blocks.values()),
        "premises": [
            "The backend trace's Rust allocation policy applies. The proof Box copies exactly "
            "the borrowed slice. Vec::try_reserve from empty uses the larger of the count "
            "and the type's minimum capacity.",
            "Assume 64-bit words, three-word Vec, Arc with two count words and inline data, "
            "and 128-byte Commitment wrapping its byte array. Fields have alignment at most "
            "16, with only alignment padding. Each scalar or enum tag receives 16 bytes, "
            "including all four fields of each RequiredBodyPolicyV1.",
        ],
        "exclusions": [
            "Panic hooks, codec controls, runtime and TLS allocations are outside the typed sum.",
            "Scratch before backend entry, validity-result construction, errors and native "
            "stack are separate. This subtotal cannot establish the whole-call peak.",
        ],
    }


def vote_frame_growth() -> list[int]:
    """Componentwise maxima of all F_VOTE RawVec requests over admitted rosters.

    Each field makes two writes, first its u32 length and then its bytes.
    Enumerate rather than substituting the longest frame into a doubling
    allocator. A shorter write can leave less spare capacity for a later one.
    Charge every superseded buffer as if still live, covering realloc overlap.
    """
    maxima = []
    for seats in range(3, 1001):
        fields = (64, 64, 64, 2, 128 * seats, 128, 64, 1, 64)
        parts = (2, len(b"PARL/MU/VOTE/v1"), 2) + tuple(n for width in fields for n in (4, width))
        events, _, _ = backend.vec_trace(parts, "frame", backend.BALLOT + "vote.rs")
        requests = [e["size"] for e in events if e["op"] == "alloc"]
        maxima.extend([0] * (len(requests) - len(maxima)))
        for i, size in enumerate(requests):
            maxima[i] = max(maxima[i], size)
    return maxima


def bond_storage() -> dict:
    """Bound the 64-bit Quantity backing separately at each admission step.

    BigInt validates minimal signed bytes before filling CanonicalNativeDigits.
    Its sole vector takes exactly the nonzero magnitude width. In particular,
    a required positive sign byte never adds a retained limb. Numeric moves
    this owner and rejects values outside its signed domain. Quantity then
    rejects negative values. Neither conversion normalizes the input.
    """
    digit_bytes = 8
    raw, numeric, accepted = 4096 // 8, 512 // 8, 128 // 8
    # The first policy check may compare eight limbs against two. The
    # second only sees accepted bonds. Both operands have scale zero by
    # short circuit. cmp_mul_u64(1, 1) still visits ten aligned limbs
    # per operand and emits an eleventh carry limb before comparison.
    return {
        "raw_backing_bytes": raw, "decoded_backing_bytes": numeric,
        "valid_backing_bytes": accepted, "limit_backing_bytes_per_check": accepted,
        "native_digit_bytes": digit_bytes,
        "decode_chunks_upper": raw // digit_bytes,
        "divisibility_probe_limbs_upper": numeric // digit_bytes,
        "native_digits_inline_buffer_bytes": raw,
        "serialize_inline_buffer_bytes_per_call": raw,
        "comparison_aligned_limbs_per_operand": 10, "comparison_product_limbs_per_operand": 11,
        "decimal_shift_passes": 0, "comparison_multiply_steps_per_check": 2 * 10,
        "comparison_digit_copies_per_check_upper": [(numeric + accepted) // digit_bytes,
                                                     2 * accepted // digit_bytes],
        "decoded_and_limit_requested_bytes_upper": numeric + accepted,
        "decoded_and_limit_buddy_bytes_upper": block_bytes(numeric, 8) + block_bytes(accepted, 8),
    }


def canonical_phases(retained: dict, widths: dict) -> dict:
    """Bound the named vote owners on both sides of the proof backend.

    H bounds the *addresses* of every excluded block throughout the call.
    A leftmost allocation of a B-byte buddy increases the highest live end
    by less than 2B, including alignment. Sum that charge over all requests
    in a phase, in any order. When a phase creates a retained owner, carry
    its full end bound. Otherwise the earlier owners have not moved and we
    can discard the scratch end. Releases never add to the bound. The
    backend returns with no live owners, so its scratch end does not
    propagate to result construction.

    Byte totals charge named owners together, even where their Rust
    lifetimes are disjoint. The simultaneous owner count uses the profile
    lifetimes and the frame's allocate-copy-free replacement order. Both
    cover normal prefixes under the stated premises, excluding failure work.

    A separate address-independent bound widens both caller inputs and
    the unvalidated context collections to their raw admission limits.
    Divide the arena into 256 KiB bins. Any buddy no larger than one bin
    intersects exactly one. Starting from an empty arena, if at most 80
    such owners are live including a new request, at least one of the
    first 80 bins is vacant immediately before that request. Leftmost
    allocation and eager coalescing keep all owners within 20 MiB by
    induction. The backend can then run under its existing end bound.
    It returns an unchanged frontend, so the argument resumes on exit.
    """
    sizes = retained["requested_upper_bytes"]
    roster = sizes["proof_list"]
    # Two Arc count words plus the boxed trait object, the forwarding Arc
    # capture and Norito's capture of the previous boxed hook (hook_scope.rs
    # and install_decode_panic_hook). Treat all three as live through exit.
    hooks = {"original_hook_arc": 48, "forwarding_hook": 16, "decode_hook": 16}
    # The two decode scopes each construct an Arc of three u64 counters.
    # A planned SequenceSpan has two usize offsets. Use the retained model's
    # per-field padding even for these two plain integer fields.
    counters = [5 * 16] * 2
    spans = [1000 * 2 * 16, 10 * 2 * 16]
    trace = backend.profile_trace("candidate")
    profile = [e["size"] for e in trace if e["op"] == "alloc"]
    heap = Buddy()
    heap.replay(trace)
    profile_live = heap.report()["peak_live_objects"]
    # Each successful context validation compares the frozen bond against
    # Quantity::from(u128::MAX). BigDigits::push moves the second native
    # limb into a two-u64 Vec. Quantity::cmp_mul_u64 uses inline products.
    # This temporary dies before the next stage, independently of the
    # decoded bond's own storage, which can still have the raw width.
    bond = bond_storage()
    if sizes["bond_digits"] != bond["valid_backing_bytes"]:
        raise ValueError("inconsistent validated bond width")
    bond_limit = bond["limit_backing_bytes_per_check"]
    # Enc(body) and its BodyContext copy. Enc(policy) has a two-byte
    # length prefix inside the largest context. Subtract the header and
    # every other field before adding the standalone header.
    body = wire._record(32, wire.HASH_ID, wire.HASH_ID, 4)
    others = wire._record(body, 64, 64, 64, 2, 8 + 1000 * wire._field(128), 64, 64)
    policy = widths["context_max_bytes"] - others - 2
    if wire._field(policy - wire.HEADER) != policy - wire.HEADER + 2:
        raise ValueError("unexpected embedded policy length prefix")
    scope = [wire.HEADER + 32, wire.HEADER + wire.HASH_ID, wire.HEADER + wire.HASH_ID]
    # ValidBlockBallot moves the proof Box. Charge network, scope, vote,
    # nullifier, auth, profile, nonce, box pointer and envelope digest.
    valid = 32 + 64 + 16 + 128 + 64 + 64 + 32 + 16 + 64
    stages = [
        ("input_copies", ["owned_envelope", "owned_context"], []),
        ("context_decode", [*hooks, "context_commitments", "required_bodies", "bond_digits"],
         counters + spans),
        ("decoded_policy_validation", [], [bond_limit]),
        ("context_profile", [], profile),
        ("derived_policy_validation", [], [bond_limit]),
        ("body_digest", [], [wire.HEADER + body] * 2),
        ("sealed_list_projection", ["proof_list"], [roster]),
        ("list_digest", [], [roster]),
        ("policy_hash", [], [policy]),
        ("scope", [], scope * 2),  # Enc and OpaqueField copies
        ("checked_context", ["encoded_context", "scoped_context_arc"], []),
        ("envelope_decode", ["envelope_proof_box"], counters),
        # authorization() clones the proof. Stamp payload and work each
        # reserve a pair of u32 field lengths, with no context copy.
        ("stamp", [], [sizes["envelope_proof_box"], widths["authorization_bytes"], 8, 8]),
        ("vote_statement", ["vote_statement_list"], [roster]),
        ("vote_validation", [], [roster]),
        ("vote_profile", [], profile),
        ("vote_authorization", [], [roster]),
        ("vote_public", ["vote_public_concat"], []),
        ("vote_message", [], [roster, *vote_frame_growth()]),
        ("after_backend", [], [4, valid]),  # envelope digest length and boxed validity
    ]
    owners = {**sizes, **hooks}
    # The decoder caps each collection at 1000 with 1010 elements in
    # aggregate. Bound both by 1000 independently. The 512-byte native
    # BigInt limit applies before Quantity and integral-bond checks.
    unvalidated = {"owned_envelope": wire.ENVELOPE_CAP, "owned_context": wire.CONTEXT_CAP,
                   "required_bodies": 1000 * 4 * 16, "bond_digits": bond["raw_backing_bytes"]}
    raw = dict(unvalidated)
    bin_bytes = block_bytes(wire.ENVELOPE_CAP, 16)
    live = set()
    phases = {}
    end = 0
    for phase, new, scratch in stages:
        if live.intersection(new) or len(new) != len(set(new)):
            raise ValueError("typed owner charged twice")
        live.update(new)
        blocks = sum(block_bytes(owners[key], 16) for key in new)
        temporary = sum(block_bytes(n, 16) for n in scratch)
        high = end + 2 * (blocks + temporary)
        if new:
            end = high
        # Entering context_profile implies successful context validation.
        # The envelope can still have its full admission width until stamp.
        if phase == "decoded_policy_validation":
            raw["bond_digits"] = bond["decoded_backing_bytes"]
        if phase == "context_profile":
            raw = {"owned_envelope": wire.ENVELOPE_CAP}
        if phase == "stamp":
            raw = {}
        requests = [raw.get(name, owners[name]) for name in live]
        requests.extend(counters + [1000 * 2 * 16] * 2 if phase == "context_decode" else scratch)
        scratch_live = len(scratch)
        if phase in ("context_profile", "vote_profile"):
            scratch_live = profile_live
        elif phase == "vote_message":
            # concat(L), the previous frame, and its replacement can overlap.
            scratch_live = 3
        if max(requests) > bin_bytes:
            raise ValueError("frontend request exceeds one bin")
        phases[phase] = {
            "new_owners": new, "scratch_requests_upper_bytes": scratch,
            "requested_upper_bytes": sum(owners[key] for key in live) + sum(scratch),
            "buddy_upper_bytes": sum(block_bytes(owners[key], 16) for key in live) + temporary,
            "including_prevalidation": {
                "owner_count_upper": len(requests), "requested_upper_bytes": sum(requests),
                "simultaneous_owner_count_upper": len(live) + scratch_live,
                "buddy_upper_bytes": sum(block_bytes(n, 16) for n in requests),
            },
            "end_above_excluded_prefix_upper_bytes": high,
            "retained_end_above_excluded_prefix_upper_bytes": end,
        }
    if live != set(owners):
        raise ValueError("typed owner missing from phase accounting")
    # Fit the carried end into the candidate's 20 MiB backend premise, and
    # check the heap separately at every earlier and later scratch peak.
    peak = max(p["end_above_excluded_prefix_upper_bytes"] for p in phases.values())
    excluded = min((20 << 20) - end, HEAP_BYTES - peak)
    named_count = max(p["including_prevalidation"]["owner_count_upper"] for p in phases.values())
    extra = (20 << 20) // bin_bytes - named_count
    if excluded < 0 or extra < 0:
        raise ValueError("insufficient suffix for typed owner bound")
    return {
        "phase_order": list(phases), "phases": phases, "hook_requested_upper_bytes": hooks,
        "bond_storage": bond,
        "outside_backend_requested_upper_bytes": max(p["requested_upper_bytes"] for p in phases.values()),
        "outside_backend_buddy_upper_bytes": max(p["buddy_upper_bytes"] for p in phases.values()),
        "backend_entry_requested_upper_bytes": sum(owners.values()),
        "backend_entry_buddy_upper_bytes": sum(block_bytes(n, 16) for n in owners.values()),
        "backend_entry_end_above_excluded_prefix_upper_bytes": end,
        "sufficient_excluded_prefix_bytes": excluded,
        "alternative_bin_bound": {
            "bin_bytes": bin_bytes, "prefix_bytes": 20 << 20,
            "raw_owner_widths": unvalidated, "raw_sequence_span_bytes_each": 1000 * 2 * 16,
            "named_live_count_upper": named_count, "excluded_live_count_allowed": extra,
            "premise": "Instead of a bound on excluded addresses, assume an initially empty "
                       "arena. All additional allocations fit one bin each and stay within the "
                       "excluded live count at every step including realloc overlap, decoder "
                       "errors and cleanup. No other allocations interleave with the backend.",
        },
        "premises": [
            "Canonical structural widths, typed_retained layouts and the backend allocation policy "
            "apply. Arc and Box captures have ordinary 64-bit layout. Each exact Enc output "
            "reserves its final length. The two planned Vecs have one span per element.",
            "All excluded requests succeed and their blocks end at or below the sufficient "
            "excluded prefix. No additional allocations interleave with the backend trace. "
            "Use the full arena quota and normal cleanup.",
        ],
        "exclusions": [
            "Codec internals, error construction, runtime, TLS, platform hook internals and "
            "stack usage remain outside this calculation. Their addresses are unproved.",
            "Only including_prevalidation and the alternative bin bound cover the wider raw "
            "collections and inputs. The excluded owner count, diagnostics and abnormal exits "
            "are unproved.",
        ],
    }


def scattered_placement(events: list[dict], retained_blocks: list[int]) -> dict:
    """Sufficient initially free regions, independent of typed owner addresses.

    Split at every release of a whole region. Within one such interval,
    project onto the regions free at its start, removing any that receive
    whole requests. Concatenation preserves all smaller buddy alignments.
    The end recurrence on the entire small trace also bounds this projection.
    Outside owners only raise the bound, and removing a vacant region can
    only lower the projected addresses. If the recurrence fits one region,
    only the first projected region can contain small occupants. Thus each
    interval with small requests costs at most one further region. Keep
    charging that region even after the interval, credit only whole frees,
    and restart the projection on the remaining completely vacant regions.
    The older bound ignoring every whole release also holds independently.
    """
    placement(events, 0)
    region = max(block_bytes(e["size"], e["align"]) for e in events if e["op"] == "alloc")
    if region <= block_bytes(960, 16) or any(
        block_bytes(b, 16) != b or b > region for b in retained_blocks
    ):
        raise ValueError("unsupported scattered placement geometry")
    small = []
    whole = []
    live = set()
    scratch_regions = 0
    scratch_charged = False
    peak = 0
    for e in events:
        if e["op"] == "alloc" and block_bytes(e["size"], e["align"]) == region:
            whole.append(e["id"])
            live.add(e["id"])
        elif e["op"] == "free" and e["id"] in live:
            live.remove(e["id"])
            scratch_charged = False
        else:
            small.append(e)
            if e["op"] != "free" and not scratch_charged:
                scratch_regions += 1
                scratch_charged = True
        peak = max(peak, len(live) + scratch_regions)
    end = placement(small, 0)["max_block_end_upper_bound"]
    required = min(peak, len(whole) + int(bool(small)))
    extra = HEAP_BYTES // region - required - len(retained_blocks)
    if end > region or extra < 0:
        raise ValueError("insufficient free regions for scattered placement proof")
    return {
        "region_bytes": region, "whole_region_allocations": whole,
        "intervals_charged_for_scratch": scratch_regions,
        "peak_regions_with_release_credit": peak,
        "small_trace_end_upper_bytes": end, "initially_free_regions_required": required,
        "typed_regions_upper": len(retained_blocks), "additional_occupied_regions_allowed": extra,
        "premise": "At backend entry all other live owners, including hooks and codec controls, "
                   "together occupy at most the additional allowed regions outside typed regions. "
                   "Full quota, no interleaved allocations and the normal backend trace apply.",
    }


def report(repo: Path) -> dict:
    """Compose verified source traces and the guarded native mapping."""
    if source_digest(repo) != REVIEWED:
        raise ValueError("workspace source changed, review storage and worker lifetimes")
    sources = backend.source_inventory(repo)
    retained = typed_retained(repo)
    phases = canonical_phases(retained, wire.report(repo))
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
                if row == "candidate" and role == "vote":
                    scattered = scattered_placement(trace, list(retained["buddy_upper_bytes"].values()))
                    # Frontend blocks stay inside this prefix by the same
                    # one-vacant-bin induction as the 20 MiB end bound. The
                    # untouched suffix supplies the required whole regions.
                    bins = phases["alternative_bin_bound"]
                    reserved = scattered["initially_free_regions_required"] * scattered["region_bytes"]
                    prefix_bytes = HEAP_BYTES - reserved
                    slots = prefix_bytes // bins["bin_bytes"]
                    simultaneous = max(
                        p["including_prevalidation"]["simultaneous_owner_count_upper"]
                        for p in phases["phases"].values()
                    )
                    if slots < simultaneous:
                        raise ValueError("insufficient bins before free regions")
                    cases[-1]["canonical_backend_phase"] = {
                        "with_hooks_requested_upper_bytes":
                            phases["backend_entry_requested_upper_bytes"] + replay["peak_requested_bytes"],
                        "with_hooks_buddy_upper_bytes":
                            phases["backend_entry_buddy_upper_bytes"] + replay["peak_block_bytes"],
                        "typed_plus_backend_requested_upper_bytes":
                            retained["sum_requested_upper_bytes"] + replay["peak_requested_bytes"],
                        "typed_plus_backend_buddy_upper_bytes":
                            retained["sum_buddy_upper_bytes"] + replay["peak_block_bytes"],
                        "scattered_placement": scattered,
                        "frontend_bins_before_free_regions": {
                            "prefix_bytes": prefix_bytes, "bin_bytes": bins["bin_bytes"],
                            "slots": slots, "named_live_count_upper": simultaneous,
                            "excluded_live_count_allowed": slots - simultaneous,
                            "premise": bins["premise"],
                        },
                    }
    return {
        "source_sha256": REVIEWED, "backend_source_sha256": sources["aggregate_sha256"],
        "reservation_max": partition(CONTROL), "workspace_limit": LIMIT,
        "minimum_block_bytes": MIN_BLOCK, "provider_box_bytes": 960,
        "provider_block_bytes": block_bytes(960, 16), "simultaneous_provider_boxes": 1,
        "cases": cases, "assumptions": backend.trace_assumptions()["rust_allocation_policy"],
        "canonical_vote_retained": retained,
        "canonical_vote_phases": phases,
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
