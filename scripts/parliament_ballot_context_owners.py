#!/usr/bin/env python3
"""Bound concurrent heap owners in ordinary V1 ballot context decoding.

Python 3.11+, standard library and checkout sources only. No environment
settings, writes, builds or verifier execution. The report covers the named
owners under the workspace model's allocation and layout assumptions.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import tomllib

if __package__:
    from . import parliament_ballot_workspace_accounting as workspace
else:
    import parliament_ballot_workspace_accounting as workspace


ROOT = Path(__file__).resolve().parents[1]
# The workspace and wire inventories cover the ordinary field walk, context,
# policy, Vec reservations and BigInt adoption. Also bind scope provenance,
# the workspace model itself and the vendored native digit configuration.
SOURCES = (
    "rust-toolchain.toml", "scripts/parliament_ballot_workspace_accounting.py",
    "crates/norito/src/core/budget_scope.rs", "crates/norito/src/core/decode_attempt.rs",
    "crates/norito/src/core/prepaid_validation.rs", "crates/norito/src/core/field_destination.rs",
    "vendor/num-bigint-0.5.1/Cargo.toml", "vendor/num-bigint-0.5.1/src/lib.rs",
    "vendor/num-bigint-0.5.1/src/macros.rs",
)
REVIEWED = "0efd5832f484ccdef175794931ee6f311ff71e3f8d45d95758241fcbfd320a06"
SEQUENCE_LIMIT = 1_000
TOTAL_LIMIT = SEQUENCE_LIMIT + 10
LIMBS = 64


def source_inventory(repo: Path = ROOT) -> dict:
    """Refuse drift in either the existing inventories or the extra dependencies."""
    digests = {
        "context_owner_sha256": workspace.source_digest(repo, SOURCES),
        "workspace_sha256": workspace.source_digest(repo),
        "typed_sha256": workspace.source_digest(repo, workspace.TYPED_FILES),
        "wire_sha256": workspace.wire.source_sha256(repo),
    }
    if digests != {
        "context_owner_sha256": REVIEWED,
        "workspace_sha256": workspace.REVIEWED,
        "typed_sha256": workspace.TYPED_REVIEWED,
        "wire_sha256": workspace.wire.SOURCE_SHA256,
    }:
        raise ValueError("context owner source changed")
    with (repo / "Cargo.lock").open("rb") as stream:
        packages = tomllib.load(stream)["package"]
    digits = [p for p in packages if p["name"] == "num-bigint" and p["version"] == "0.5.1"]
    primitives = [p for p in packages if p["name"] == "iroha_primitives"]
    if (len(digits) != 1 or "source" in digits[0] or len(primitives) != 1
            or [d for d in primitives[0]["dependencies"] if d.split()[0] == "num-bigint"]
            != ["num-bigint 0.5.1"]):
        raise ValueError("vendored native digit dependency changed")
    return digests


def count_layouts(commitments: int, bodies: int, limbs: int) -> dict[str, tuple[int, ...]]:
    """Return simultaneous upper layouts for one tuple of admitted counts.

    read_seq_len_slice charges the shared count before SequenceHeader::plan
    can allocate. A rejected second count therefore adds no owner. Each
    decode_sequence_values reserves the destination once, pushes at most
    one item per span and drops its plan before returning to the containing
    record. The commitments survive into required_bodies. Both destinations
    survive into the later sortition_policy.minimum_citizenship_bond.

    CanonicalNativeDigits uses inline scratch. A zero or one-limb magnitude
    stays inline, otherwise a single full-capacity native Vec moves through
    BigUint, Numeric and Quantity. Count the raw width even on rejection.
    """
    if (any(type(x) is not int or not 0 <= x <= SEQUENCE_LIMIT for x in (commitments, bodies))
            or commitments + bodies > TOTAL_LIMIT or type(limbs) is not int or not 0 <= limbs <= LIMBS):
        raise ValueError("outside the raw context count domain")
    # RawVec::try_reserve from empty, element widths in 2..=1024.
    n = max(4, commitments) if commitments else 0
    m = max(4, bodies) if bodies else 0
    return {
        "commitments": (128 * n, 32 * n),
        "required_bodies": (128 * n, 64 * m, 32 * m),
        "bond": (128 * n, 64 * m, 8 * limbs if limbs > 1 else 0),
    }


def _totals(layouts: tuple[int, ...]) -> dict[str, int]:
    """An empty Vec or inline magnitude occupies no buddy block."""
    blocks = [workspace.block_bytes(size, 16) for size in layouts if size]
    return {"requested_upper_bytes": sum(layouts), "buddy_upper_bytes": sum(blocks),
            "simultaneous_owner_count_upper": len(blocks)}


def _fixed_owners(phases: dict) -> dict[str, int]:
    """Reconcile the exact wide context phase before replacing its variable part."""
    bins = phases["alternative_bin_bound"]
    inputs = phases["phases"]["input_copies"]
    context = phases["phases"]["context_decode"]
    hooks = {"original_hook_arc": 48, "forwarding_hook": 16, "decode_hook": 16}
    raw = {"owned_envelope": 262_144, "owned_context": 163_840,
           "required_bodies": 64_000, "bond_digits": 512}
    fixed = (raw["owned_envelope"], raw["owned_context"], *hooks.values(), 80, 80)
    broad = _totals((*fixed, 128_000, 64_000, 512, 32_000, 32_000))
    bond = phases["bond_storage"]
    if (phases["phase_order"][:2] != ["input_copies", "context_decode"]
            or inputs["new_owners"] != ["owned_envelope", "owned_context"]
            or inputs["scratch_requests_upper_bytes"]
            or phases["hook_requested_upper_bytes"] != hooks
            or context["new_owners"] != [*hooks, "context_commitments", "required_bodies", "bond_digits"]
            or context["scratch_requests_upper_bytes"] != [80, 80, 32_000, 320]
            or bins["raw_owner_widths"] != raw or bins["raw_sequence_span_bytes_each"] != 32_000
            or bins["bin_bytes"] != 262_144 or bond["raw_backing_bytes"] != 512
            or bond["native_digit_bytes"] != 8 or bond["decode_chunks_upper"] != LIMBS
            or context["including_prevalidation"] != {**broad, "owner_count_upper": 12}):
        raise ValueError("inconsistent context phase owners")
    return _totals(fixed)


def refine(phases: dict) -> dict:
    """Narrow simultaneous occupancy for source-checked canonical phases.

    For fixed commitment count all capacities, rounded blocks and nonempty
    owner counts are monotone in body count and magnitude width. Evaluate
    that row's upper corner. Maximize each metric separately across rows
    and windows. No single encoding need attain these maxima together.
    """
    fixed = _fixed_owners(phases)
    windows = {}
    pairs = 0
    for n in range(SEQUENCE_LIMIT + 1):
        m = min(SEQUENCE_LIMIT, TOTAL_LIMIT - n)
        pairs += m + 1
        for window, layouts in count_layouts(n, m, LIMBS).items():
            peak = windows.setdefault(window, {})
            for key, value in _totals(layouts).items():
                peak[key] = max(peak.get(key, 0), value)
    variable = {key: max(row[key] for row in windows.values()) for key in fixed}
    return {
        "schema": "parliament-ballot-context-owners-v1",
        "count_pairs": pairs, "native_limb_count_range": [0, LIMBS],
        "windows": windows, "fixed_owners": fixed, "sequence_and_bond": variable,
        "including_prevalidation": {key: fixed[key] + variable[key] for key in fixed},
        "assumptions": [
            "Ordinary serial canonical decode with the same cumulative sequence budget for both fields.",
            "64-bit workspace layout, alignment at most 16, RawVec growth from empty and native u64 digits.",
            "Both input copies, three hook owners and two decode counter owners remain charged throughout.",
        ],
        "exclusions": [
            "Count pairs overapproximate the byte and allocation quotas and structural checks.",
            "Only named concurrent owners are bounded. Cumulative charges and address bounds are unchanged.",
            "Excludes diagnostic buffers, other codec and runtime allocations, prepared destinations, "
            "unwind, stack, TLS and native storage outside the modeled buddy blocks.",
        ],
        "all_inputs_proved": False, "complete_allocation_coverage": False,
        "complete_workspace_certificate": False, "worker_executed": False,
        "independent_review": False, "profile_qualified": False, "production_qualified": False,
    }


def report(repo: Path = ROOT) -> dict:
    """Recompute the workspace phase and bind all reviewed input sources."""
    sources = source_inventory(repo)
    phases = workspace.canonical_phases(workspace.typed_retained(repo), workspace.wire.report(repo))
    return {"sources": sources, **refine(phases)}


def workspace_certificate(workers: Path | None, repo: Path = ROOT) -> dict:
    """The compiled obligations of the workspace term and whether all of them are discharged."""
    if __package__:
        from . import parliament_ballot_worker_obligations as ledger
    else:
        import parliament_ballot_worker_obligations as ledger
    decided = ledger.evaluate(workers, repo)
    return {"compiled_obligations": [row for row in decided["obligations"] if row["term"] == ledger.WORKSPACE],
            "trusted_base": decided["trusted_base"],
            "complete_workspace_certificate": ledger.WORKSPACE not in decided["terms_remaining"]}


def main(argv: list[str] | None = None) -> int:
    """Print the inventory. Only the ledger over finished workers can complete the workspace."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workers", type=Path, help="evidence directory of parliament_ballot_worker_obligations.py")
    parser.add_argument("--require-complete", action="store_true")
    args = parser.parse_args(argv)
    try:
        result = report()
        result.update(workspace_certificate(args.workers))
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2, sort_keys=True))
    return int(args.require_complete and not result["complete_workspace_certificate"])


if __name__ == "__main__":
    raise SystemExit(main())
