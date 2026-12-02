#!/usr/bin/env python3
"""Check the reviewed Rust anchors of the Sumeragi Lean models.

Requires Python 3.11+ and this checkout. Paths resolve relative to this file.
Run with --check (the default). Run with --refresh after reviewing the affected
model, its hypotheses, and the changed Rust item. A matching digest records that
review for a particular source revision. Kernel checking is a separate Lake job.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
from pathlib import Path

from isi_catalog import CatalogError, rust_item

ROOT = Path(__file__).resolve().parents[2]
MANIFEST = ROOT / "formal" / "lean" / "sumeragi_anchors.json"

# Each group names a reviewed model and the code supplying its concrete inputs
# and rules. The same handler can discharge obligations for several models.
MODELS = {
    "Sumeragi.AvailabilitySafety": {
        "availability": ("fn validate(", "fn shape(", "fn codec_shape("),
        "availability/artifact": (
            "fn content_end(", "fn unsigned_content(", "fn content_digest(", "fn row_digest(",
            "fn statement(", "fn verify_availability<", "fn verify_manifest<",
            "impl VerifiedAvailability<'_> {", "impl VerifiedManifest<'_> {",
        ),
        "availability/artifact/acquisition": ("fn prepare(", "fn push(", "fn reconstruct(", "fn complete("),
        "availability/artifact/custody": ("fn check_header(", "fn reconstruct(", "fn finish("),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn new(payload:", "fn chunk_range(", "fn row_bytes(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/funded.rs": ("fn reconstruct_funded(",),
    },
    "Sumeragi.AvailabilityFrontier": {
        "availability/artifact/acquisition": (
            "pub fn new(source:", "fn prepare(", "fn push(", "fn reconstruct(",
        ),
    },
    "Sumeragi.AvailabilityInterpolation": {
        "crates/iroha_primitives/src/erasure/rs16.rs": (
            "fn gf_pow(", "fn systematic_weights(", "fn interpolation_row(", "fn prepare(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/compact/line.rs": ("fn select_basis(",),
        "crates/iroha_primitives/src/erasure/rs16/compact.rs": (
            "fn selected_weights(", "fn encode_parity_rows(", "fn reconstruct_with_backend(",
        ),
        "crates/iroha_primitives/src/erasure/rs16/kernel.rs": ("fn combine<'a>(",),
    },
    "Sumeragi.AvailabilityLiveness": {
        "availability/artifact/acquisition": (
            "fn is_local_refusal(", "fn push(", "fn complete(", "fn reconstruct(",
        ),
        "availability/artifact/custody": ("fn reconstruct(", "fn finish("),
        "availability/artifact/author": ("fn prepare(",),
        "crates/iroha_core/src/sumeragi/driver/payload_jobs.rs": ("impl NetworkAcquisition {",),
        "crates/iroha_core/src/sumeragi/driver/payload_worker.rs": ("fn receive(",),
    },
    "Sumeragi.AvailabilityBroadcast": {
        "crypto": ("fn verify_qc(",),
        "machine/proposal": ("fn put_body(", "fn try_prepare("),
        "machine/votes": ("fn record_vote(", "fn try_commit("),
        "machine/propose": ("fn on_payload_authored(",),
        "machine/sync": ("fn on_body(",),
        "crates/iroha_core/src/sumeragi/driver/mod.rs": ("fn route(",),
        "crates/iroha_core/src/sumeragi/driver/barrier.rs": ("fn gated(", "fn admit(", "fn release("),
        "crates/iroha_core/src/sumeragi/driver/persist.rs": ("fn done(",),
        "crates/iroha_core/src/sumeragi/driver/payload_jobs.rs": ("fn next_row_index(", "fn chunk("),
        "crates/iroha_core/src/sumeragi/driver/payload_worker.rs": ("fn send(",),
    },
    "Sumeragi.Committee": {
        "types": ("fn fault_threshold(", "fn quorum(", "fn keys_of(", "fn is_well_formed(&self, n:"),
        "crypto": ("fn verify_qc(", "fn verify_tc_inner(", "fn form_qc(", "fn form_tc("),
    },
    "Sumeragi.Signer": {
        "machine/mod": ("fn signer(", "fn persist("),
        "machine/proposal": ("fn try_prepare(",),
        "machine/votes": ("fn record_vote(", "fn on_qc(", "fn try_commit("),
        "machine/timeout": ("fn sign_timeout(", "fn advance_to("),
        "machine/restart": ("fn restore_round(",),
        "safety": ("fn timeout_view(", "fn resume_view(", "fn classify(", "fn anchored("),
    },
    "Sumeragi.Recovery": {
        "machine/intake": ("fn on_echo(", "fn check_anchoring(", "fn answer_probe("),
        "machine/restart": ("fn restore(", "fn restore_round("),
        "machine/round": ("fn enter_height(", "fn commit_height("),
        "safety": (
            "fn classify(", "fn abstain_below(", "fn check_recommit<", "fn anchor_threshold(",
            "fn anchored(", "fn select_signer(",
        ),
        "preimage": ("fn echo_preimage(",),
    },
    "Sumeragi.Safety": {
        "message": ("fn max_hq(", "fn justify_defect(", "fn header_defect("),
        "crypto": ("fn verify_qc(", "fn verify_tc_inner("),
        "machine/mod": ("fn verify_qc_cached(", "fn verify_tc_cached("),
        "machine/proposal": (
            "const NO_TC_RULE:", "fn on_proposal(", "fn check_justify(", "fn check_header(",
            "fn accept_proposal(", "fn certified_results(", "fn try_prepare(",
        ),
        "machine/propose": ("fn try_repropose(", "fn send_proposal("),
        "machine/votes": ("fn on_qc(", "fn try_commit("),
        "machine/timeout": ("fn sign_timeout(",),
        "preimage": ("fn vote_preimage(", "fn tmo_preimage("),
    },
    "Sumeragi.Chain": {
        "message": ("fn parent_defect(", "fn header_defect("),
        "machine/proposal": (
            "fn check_parent(", "fn check_header(", "fn on_proposal(", "fn on_executed(",
            "fn try_prepare(",
        ),
        "machine/sync": ("fn on_body(",),
        "machine/votes": ("fn record_vote(",),
        "availability/artifact": ("fn verify_manifest<", "fn verify_availability<", "fn check_payload("),
        "availability/artifact/custody": ("fn reconstruct(", "fn check_header("),
        "availability/artifact/author": ("fn prepare(",),
        "machine/round": ("fn commit_height(", "fn install_commit(", "fn applied_config_updates("),
        "preimage": ("fn block_hash_preimage(",),
    },
    "Sumeragi.Rotation": {
        "topology": ("fn from_parts(", "fn leader(&self, view:", "fn modulo("),
    },
    "Sumeragi.Synchronization": {
        "machine/votes": ("fn on_qc(",),
        "machine/timeout": (
            "fn timeout_insert(", "fn on_timeout(", "fn sign_timeout(", "fn on_verified_tc(",
            "fn advance_to(",
        ),
        "machine/restart": ("fn restore_round(",),
        "safety": ("fn resume_view(",),
        "machine/timers": ("fn unsettled(", "fn status_deadline(", "fn broadcast_status("),
        "machine/intake": ("fn on_status(", "fn status_message("),
    },
    "Sumeragi.Liveness": {
        "pacemaker": (
            "fn view_timeout(t_base:", "fn uncapped_timeouts(", "fn level(&self, view:",
            "fn stage2_deadline(&self, t_lastvote:",
        ),
        "machine/propose": ("fn propose(", "fn try_repropose("),
        "machine/proposal": ("fn try_prepare(",),
        "machine/votes": (
            "fn try_form_qc(", "fn on_qc(", "fn try_commit(", "fn route(", "fn raise_stage(",
        ),
        "machine/timeout": (
            "fn sign_timeout(", "fn timeout_insert(", "fn try_form_tc(", "fn on_verified_tc(",
            "fn advance_to(",
        ),
        "machine/timers": (
            "fn stage_tick(", "fn retransmit_tick(", "fn view_deadline(", "fn rebroadcast(",
            "fn unsettled(", "fn status_deadline(", "fn broadcast_status(",
        ),
        "machine/intake": ("fn status_message(", "fn on_status("),
    },
    "Sumeragi.Pacemaker": {
        "pacemaker": (
            "fn view_timeout(t_base:", "fn level_cap(t_base:", "fn uncapped_timeouts(",
            "const MAX_VIEW_TIMEOUT:", "fn effective_t_max(", "fn level(&self, view:",
            "fn timeout_at(&self, level:",
        ),
    },
    "Sumeragi.Durability": {
        "machine/mod": ("fn persist(",),
        "machine/restart": ("fn restore_round(",),
        "machine/intake": ("fn check_anchoring(",),
        "crates/iroha_core/src/sumeragi/driver/barrier.rs": (
            "fn gated(", "fn persisting(", "fn superseded(", "fn admit(", "fn release(",
        ),
        "crates/iroha_core/src/sumeragi/driver/mod.rs": ("fn route(", "fn effect("),
    },
}


def reviewed_sources() -> dict[str, dict[str, str]]:
    """Read the implementation at each anchor and hash the complete Rust item."""
    result = {}
    for model, files in MODELS.items():
        model_path = ROOT / "formal/lean" / Path(*model.split(".")).with_suffix(".lean")
        if not model_path.is_file():
            raise CatalogError(f"missing Lean module {model}")
        items = {}
        for module, declarations in files.items():
            path = module if module.endswith(".rs") else f"crates/iroha_sumeragi/src/{module}.rs"
            for declaration in declarations:
                anchor = f"{path}::{declaration}"
                _, _, source = rust_item(anchor)
                items[anchor] = hashlib.sha256(source.encode("utf-8")).hexdigest()
        result[model] = items
    return result


def differences(actual: dict, pinned: dict) -> list[str]:
    """List stale items and changes to the set of reviewed anchors."""
    problems = []
    for model in sorted(actual.keys() | pinned.keys()):
        if model not in actual or model not in pinned:
            problems.append(f"{model}: changed set of reviewed models")
            continue
        items, expected = actual[model], pinned[model]
        if not isinstance(expected, dict):
            problems.append(f"{model}: malformed source anchor table")
            continue
        for anchor in sorted(items.keys() | expected.keys()):
            if anchor not in items or anchor not in expected:
                problems.append(f"{model}: changed set of Rust anchors: {anchor}")
            elif items[anchor] != expected[anchor]:
                problems.append(f"{model}: Rust source changed: {anchor}")
    return problems


def main() -> int:
    """Check the manifest or refresh it after a source/model review."""
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true", help="check reviewed source digests (default)")
    mode.add_argument("--refresh", action="store_true", help="write the reviewed source digests")
    args = parser.parse_args()
    try:
        actual = reviewed_sources()
        if args.refresh:
            MANIFEST.write_text(json.dumps(actual, indent=2, sort_keys=True) + "\n", encoding="utf-8")
            return 0
        pinned = json.loads(MANIFEST.read_text(encoding="utf-8"))
        if not isinstance(pinned, dict):
            raise ValueError("malformed reviewed source manifest")
        problems = differences(actual, pinned)
        if problems:
            print("\n".join(problems), file=sys.stderr)
            return 1
    except (CatalogError, OSError, ValueError) as error:
        print(error, file=sys.stderr)
        return 1
    print(f"Sumeragi source anchors match for {len(actual)} Lean models.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
