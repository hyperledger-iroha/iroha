#!/usr/bin/env python3
"""Orchestrate real-process AtomicPrivateSettlementV1 release experiments.

The runner has two deliberately separate phases:

* ``plan`` freezes the exact N=2,3,4,8,16 matrix, harness executable,
  hardware description, configurations, canaries, and request identities.
  A plan is scaffolding and is never qualification evidence.
* ``execute`` requires ten retained fresh N=3 smoke successes at the same signed
  clean source revision, invokes the frozen external process harness once per request, validates every acknowledgement
  and measurement, and writes a publication fragment only after the complete
  matrix passes.

The external harness is the component that must start real Iroha processes,
exercise authenticated HTTP route control and process restarts, and capture the
network/storage surfaces.  This script never substitutes synthetic values for
missing harness output.  The harness protocol is a JSON request/response file
contract described by :func:`invoke_harness` and validated below.
Execution uses permanent owner-only attempt directories. Every request, raw
stream, response, evidence file and terminal outcome is retained on failure;
the frozen plan remains the denominator and no retry replaces a failed job.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import csv
import hashlib
import json
import math
import os
import re
import signal
import stat
import struct
import subprocess
import sys
import tempfile
import time
from collections.abc import Mapping, Sequence
from pathlib import Path, PurePosixPath
from typing import Any

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import private_settlement_benchmark_report as benchmark_report
import private_settlement_capture_split as capture_split
import private_settlement_fault_report as fault_report
import private_settlement_leakage_audit as leakage_audit
import private_settlement_release_evidence as release_evidence
import private_settlement_attempt_accounting as attempt_accounting
import private_settlement_session_control as session_control
import private_settlement_campaign_lifetime as campaign_lifetime

VERSION = 1
PROTOCOL = "AtomicPrivateSettlementV1"
PARTICIPANTS = (2, 3, 4, 8, 16)
PRIMARY_PARTICIPANTS = 3
VALIDATORS_PER_DATASPACE = 4
GLOBAL_VALIDATORS = 4
QUORUM = "3-of-4"
RAYON_WORKER_THREADS = 8
VALIDATOR_WORKER_THREADS = 4
CARGO_BUILD_JOBS = 1
CARGO_RELEASE_CODEGEN_UNITS = 1
CARGO_INCREMENTAL = False
PROFILES = ("private", "transparent_control")
PUBLIC_PARTICIPANT_VISIBILITY = "public"
RESTRICTED_PARTICIPANT_VISIBILITY = "restricted"
MIN_FAULT_SEEDS = 10
MAX_FAULT_SEEDS = 256
MAX_SEED = (1 << 64) - 1
MIN_WARMUPS = 5
MIN_MEASURED = 30
MAX_WARMUPS = 1_000
MAX_MEASURED = 1_000
MIN_BOOTSTRAP_ITERATIONS = 100
MAX_BOOTSTRAP_ITERATIONS = 10_000_000
MAX_OBSERVATION_COUNT = (1 << 64) - 1
DEFAULT_BOOTSTRAP_ITERATIONS = 2_000
MAX_HARNESS_RESPONSE_BYTES = 16 * 1024 * 1024
# Each fresh trial needs a Prepare registration and a finalization carrier.
# There are nine route-loss trials, three route holds, and one restart trial;
# this live harness injects no in-node persistence cuts or expiry-only trials.
REAL_PROCESS_BLOCK_CADENCE_SECONDS = 4
FAULT_CAMPAIGN_TRIALS = 13
FAULT_BUNDLE_EXPIRY_BLOCKS = 96
FAULT_HARNESS_PROTOCOL_FLOOR_SECONDS = (
    FAULT_CAMPAIGN_TRIALS * 2 * REAL_PROCESS_BLOCK_CADENCE_SECONDS
)
# Leave substantial headroom above the deterministic floor for 16 processes,
# native proofs, restart recovery, and control acknowledgements.
DEFAULT_HARNESS_TIMEOUT_SECONDS = 7_200
GIT_OBJECT = re.compile(r"(?:[0-9a-f]{40}|[0-9a-f]{64})")
SHA256 = re.compile(r"[0-9a-f]{64}")
IROHA_HASH_LITERAL = re.compile(r"hash:([0-9A-F]{64})#[0-9A-F]{4}")

SURFACE_FILES: Mapping[str, str] = {
    "block_wire_capture": "block-wire.bin",
    "event_capture": "events.json",
    "kura_artifact": "kura.bin",
    "merge_artifact": "merge.bin",
    "operator_log": "operator.json",
    "public_p2p_capture": "public-p2p.pcapng",
    "query_capture": "queries.json",
    "restricted_audit_source": "restricted-audit-sources.bin",
    "restricted_p2p_capture": "restricted-p2p.pcapng",
    "restricted_packet_source": "raw-loopback.pcap",
    "sanitized_capture": "sanitized-capture.pcapng",
    "snapshot_artifact": "snapshot.bin",
    "telemetry_capture": "telemetry.json",
    "torii_capture": "torii.pcapng",
}
REQUIRED_DIFFERENTIAL_STATE_CHANGES = {
    "block_wire_capture",
    "kura_artifact",
    "snapshot_artifact",
}

COMMON_RESPONSE_FIELDS = {
    "version",
    "protocol",
    "request_id",
    "invocation_nonce",
    "kind",
    "commit",
    "hardware_sha256",
    "hardware_profile_sha256",
    "configuration_sha256",
    "participants",
    "passed",
    "mandatory_signed_rs16_da_rbc",
    "signed_rs16_da_observations",
    "authenticated_private_settlement_route_control",
    "process_inventory",
    "payload",
}
LEAKAGE_PAYLOAD_FIELDS = {
    "variant",
    "canaries_injected",
    "canary_commitments",
    "only_secret_fields_changed",
    "capture_complete",
    "finalized_receipt_observed",
    "successful_leg_applications",
    "each_leg_applied_exactly_once",
    "continuous_atomicity_checks",
    "partial_visible_observations",
    "partial_spendable_observations",
    "capture_provenance",
    "artifacts",
    "traffic_counts",
}
LEAKAGE_ARTIFACT_FIELDS = {
    "surface",
    "relative_name",
    "sha256",
    "bytes",
    "source_sha256",
    "source_bytes",
    "source_count",
}
LEAKAGE_BLOCK_WIRE_MAGIC_V1 = b"APSBLK1\0"
LEAKAGE_ARTIFACT_FRAME_DOMAIN_V2 = b"iroha:aps-leakage-artifact:v2\0"
LEAKAGE_RESTRICTED_SOURCE_DOMAIN_V2 = b"APSRAW2\0"
LEAKAGE_STORAGE_INVENTORY_VERSION = 2
# Public digest frame kind of each validator storage group.
LEAKAGE_STORAGE_GROUP_KINDS: Mapping[str, str] = {
    "kura_artifact": "kura",
    "merge_artifact": "merge",
    "snapshot_artifact": "snapshot",
}
# The harness's declared validator storage components (`LEAKAGE_STORAGE_COMPONENTS_V2`):
# id, storage root, path pattern, archive group, class and requirement. Patterns use the
# tokens {hex64} (64 lowercase hex digits), {chunkhex} (one to three lowercase hex digits,
# the tiered writer's `MANIFEST_CHUNK_MAX_DIGITS`), {dec20} (20 digits of a u64), {dec} (a
# u64 in canonical decimal) and {segment} (one of LEAKAGE_TIERED_SEGMENT_DIRS); `@file`
# names a file root itself and `@file<suffix>` its companion. Each validator's storage
# inventory is replayed against this table.
LEAKAGE_STORAGE_COMPONENTS: tuple[tuple[str, str, str, str, str, str], ...] = (
    ("kura_store_lock", "kura", ".kura.lock", "kura_artifact", "marker", "optional"),
    ("canonical_block_data", "kura", "blocks/canonical/blocks.data", "merge_artifact", "content", "exported"),
    ("canonical_block_index", "kura", "blocks/canonical/blocks.index", "merge_artifact", "content", "present"),
    ("canonical_block_hashes", "kura", "blocks/canonical/blocks.hashes", "merge_artifact", "content", "present"),
    ("canonical_block_count", "kura", "blocks/canonical/blocks.count.norito", "merge_artifact", "content", "present"),
    ("canonical_da_block", "kura", "blocks/canonical/da_blocks/{dec20}.norito", "merge_artifact", "content", "optional"),
    ("lane_block_data", "kura", "blocks/instances/{hex64}/blocks.data", "merge_artifact", "content", "present"),
    ("lane_block_index", "kura", "blocks/instances/{hex64}/blocks.index", "merge_artifact", "content", "present"),
    ("lane_block_hashes", "kura", "blocks/instances/{hex64}/blocks.hashes", "merge_artifact", "content", "present"),
    ("lane_block_count", "kura", "blocks/instances/{hex64}/blocks.count.norito", "merge_artifact", "content", "present"),
    ("lane_block_incarnation", "kura", "blocks/instances/{hex64}/.lane-incarnation.norito", "merge_artifact", "content", "present"),
    ("lane_da_block", "kura", "blocks/instances/{hex64}/da_blocks/{dec20}.norito", "merge_artifact", "content", "optional"),
    ("lane_frame", "kura", "lanes/{hex64}/{dec20}.frame", "merge_artifact", "content", "exported"),
    ("lane_frame_custody_lock", "kura", "lanes/{hex64}/.custody.lock", "merge_artifact", "marker", "optional"),
    ("da_shard_cursor_journal", "kura", "da-shard-cursors.norito", "kura_artifact", "content", "present"),
    ("lane_geometry_journal", "kura", "lane_geometry_journal.norito", "kura_artifact", "content", "present"),
    ("query_index_status", "kura", "query-index-status.norito", "kura_artifact", "content", "present"),
    ("native_context", "kura", "native-contexts/{dec20}-{hex64}.nrt", "kura_artifact", "content", "exported"),
    ("native_context_piece", "kura", "native-contexts/piece-{hex64}.ncs", "kura_artifact", "content", "optional"),
    ("fastpq_artifact", "kura", "fastpq_artifacts_v1/{dec20}-{hex64}.fqs", "kura_artifact", "content", "optional"),
    ("private_settlement_sidecar_record", "kura", "private-settlement-sidecars-v1/{hex64}.aps1", "kura_artifact", "content", "committee_exported"),
    ("private_settlement_sidecar_inventory", "kura", "private-settlement-sidecars-v1/.inventory/{dec}", "kura_artifact", "content", "optional"),
    ("private_settlement_sidecar_inventory_size", "kura", "private-settlement-sidecars-v1/.inventory-size", "kura_artifact", "content", "present"),
    ("private_settlement_sidecar_writer_lock", "kura", "private-settlement-sidecars-v1/.staging/.writer.lock", "kura_artifact", "marker", "optional"),
    ("snapshot_current_pointer", "snapshot", "current", "snapshot_artifact", "content", "exported"),
    ("snapshot_generation", "snapshot", "generations/{hex64}/snapshot.data", "snapshot_artifact", "content", "exported"),
    ("snapshot_generation", "snapshot", "generations/{hex64}/snapshot.sha256", "snapshot_artifact", "content", "exported"),
    ("snapshot_generation", "snapshot", "generations/{hex64}/snapshot.sig", "snapshot_artifact", "content", "exported"),
    ("snapshot_generation", "snapshot", "generations/{hex64}/snapshot.fast.norito", "snapshot_artifact", "content", "exported"),
    ("snapshot_generation", "snapshot", "generations/{hex64}/snapshot.merkle.json", "snapshot_artifact", "content", "exported"),
    ("snapshot_checkpoint", "snapshot", "checkpoints/{dec}-{dec}/snapshot.data", "snapshot_artifact", "content", "optional"),
    ("snapshot_checkpoint", "snapshot", "checkpoints/{dec}-{dec}/snapshot.sha256", "snapshot_artifact", "content", "optional"),
    ("snapshot_checkpoint", "snapshot", "checkpoints/{dec}-{dec}/snapshot.sig", "snapshot_artifact", "content", "optional"),
    ("snapshot_checkpoint", "snapshot", "checkpoints/{dec}-{dec}/snapshot.fast.norito", "snapshot_artifact", "content", "optional"),
    ("snapshot_checkpoint", "snapshot", "checkpoints/{dec}-{dec}/snapshot.merkle.json", "snapshot_artifact", "content", "optional"),
    ("tiered_state_cold_manifest", "tiered_state_cold", "{dec20}/manifest.json", "kura_artifact", "content", "present"),
    ("tiered_state_cold_manifest_chunk", "tiered_state_cold", "{dec20}/manifest/{chunkhex}.json", "kura_artifact", "content", "optional"),
    ("tiered_state_cold_payload", "tiered_state_cold", "{dec20}/{segment}/{dec}-{hex64}.bin", "kura_artifact", "content", "optional"),
    ("sccp_keeper_key", "sccp_keeper_key", "keeper.key", "kura_artifact", "secret", "optional"),
    ("soracloud_runtime_snapshot", "soracloud_runtime", "runtime_snapshot.json", "kura_artifact", "content", "optional"),
    ("sorafs_service_state_lock", "sorafs_storage", "pdp-provider/pdp-provider-state.lock", "kura_artifact", "marker", "optional"),
    ("sorafs_service_state_lock", "sorafs_storage", "potr-receipts/potr-receipts-state.lock", "kura_artifact", "marker", "optional"),
    ("sorafs_service_state_lock", "sorafs_storage", "proof-outcome-forwarder/proof-outcome-forwarder-state.lock", "kura_artifact", "marker", "optional"),
    ("sorafs_service_state_lock", "sorafs_storage", "repair-transaction-forwarder/repair-transaction-forwarder-state.lock", "kura_artifact", "marker", "optional"),
    ("sorafs_service_state_lock", "sorafs_storage", "orderbook-transaction-forwarder/orderbook-transaction-forwarder-state.lock", "kura_artifact", "marker", "optional"),
    ("sorafs_service_state_lock", "sorafs_storage", "reserve-transaction-forwarder/reserve-transaction-forwarder-state.lock", "kura_artifact", "marker", "optional"),
    ("sorafs_service_state_lock", "sorafs_storage", "appeal-finance-transaction-forwarder/appeal-finance-transaction-forwarder-state.lock", "kura_artifact", "marker", "optional"),
    ("soranet_ticket_revocations", "soranet_ticket_revocations", "@file", "kura_artifact", "content", "optional"),
    ("soranet_ticket_revocations_lock", "soranet_ticket_revocations", "@file.lock", "kura_artifact", "marker", "optional"),
    ("da_replay_cursor_journal", "da_replay_cache", "replay_cursors.journal", "kura_artifact", "content", "present"),
    ("sumeragi_record_store_id", "sumeragi_records", "store_id", "kura_artifact", "content", "present"),
    ("sumeragi_safety_record", "sumeragi_records", "{hex64}/{hex64}.record", "kura_artifact", "content", "exported"),
    ("sumeragi_installation_log", "sumeragi_installation_log", "@file", "kura_artifact", "content", "exported"),
    ("sumeragi_body_custody_lock", "sumeragi_bodies", "bodies/{hex64}/.custody.lock", "kura_artifact", "marker", "present"),
    ("sumeragi_body", "sumeragi_bodies", "bodies/{hex64}/{dec20}/{hex64}", "kura_artifact", "content", "optional"),
)
# The harness's storage roots (`LEAKAGE_STORAGE_ROOT_IDS_V2`): id, configuration key and kind.
LEAKAGE_STORAGE_ROOTS: tuple[tuple[str, str, str], ...] = (
    ("kura", "kura.store_dir", "directory"),
    ("snapshot", "snapshot.store_dir", "directory"),
    ("tiered_state_cold", "tiered_state.cold_store_root", "directory"),
    ("tiered_state_da", "tiered_state.da_store_root", "directory"),
    ("streaming_sessions", "streaming.session_store_dir", "directory"),
    ("soracloud_runtime", "soracloud_runtime.state_dir", "directory"),
    ("soranet_ticket_revocations", "network.soranet_handshake.pow.revocation_store_path", "file"),
    ("torii_data", "torii.data_dir", "directory"),
    ("da_replay_cache", "torii.da_ingest.replay_cache_store_dir", "directory"),
    ("da_manifests", "torii.da_ingest.manifest_store_dir", "directory"),
    ("sorafs_storage", "sorafs.storage.data_dir", "directory"),
    ("sorafs_por", "sorafs.por.state_dir", "directory"),
    ("sorafs_pop_issuer", "sorafs.storage.pop_credentials.issuer_state_dir", "directory"),
    ("sorafs_pop_wallet", "sorafs.storage.pop_credentials.wallet_state_dir", "directory"),
    ("sorafs_moderation_checkpoint", "sorafs.storage.moderation_orchestrator.checkpoint_path", "file"),
    ("sorafs_evidence_viewer_checkpoint", "sorafs.storage.evidence_viewer.checkpoint_path", "file"),
    ("sorafs_reputation", "sorafs.storage.reputation_runtime.state_dir", "directory"),
    ("sorafs_reserve_transparency", "sorafs.storage.reserve_transparency_runtime.state_dir", "directory"),
    ("sorafs_hedging_billing", "sorafs.storage.hedging_billing_runtime.state_dir", "directory"),
    ("bootle_lantern_issuer", "torii.privacy_bootle_lantern_issuer.state_dir", "directory"),
    ("sumeragi_records", "sumeragi.records_dir", "directory"),
    ("sumeragi_installation_log", "sumeragi.installation_log", "file"),
    ("sumeragi_bodies", "derived:<kura.store_dir>-sumeragi-bodies", "directory"),
    ("sccp_keeper_key", "sccp.keeper.key_dir", "directory"),
)
# The harness's tiered-state segment directories (`LEAKAGE_TIERED_SEGMENT_DIRS`, the tiered
# writer's `tiered_segment_table!`).
LEAKAGE_TIERED_SEGMENT_DIRS: tuple[str, ...] = (
    "domains",
    "accounts",
    "account_rekey_records",
    "account_recovery_policies",
    "account_recovery_requests",
    "asset_definitions",
    "asset_definition_alias_bindings",
    "assets",
    "asset_metadata",
    "axt_policies",
    "axt_handle_counters",
    "axt_asset_incarnations",
    "asset_definition_direct_homes",
    "axt_replay_ledger",
    "axt_spend_nonce_ledger",
    "axt_source_transfer_replay_ledger",
    "axt_handle_budget_ledger",
    "nfts",
    "rwas",
    "roles",
    "account_permissions",
    "account_roles",
    "tx_sequences",
    "verifying_keys",
    "runtime_change_sets",
    "privacy_protocol_policies",
    "privacy_pgc_accounts",
    "privacy_pgc_pool_invariants",
    "privacy_nullifiers",
    "privacy_commitments",
    "privacy_roots",
    "privacy_root_heads",
    "kagemusha_wallet_ledger",
    "private_settlement_governance",
    "private_settlement_pools",
    "private_settlement_roots",
    "private_settlement_nullifiers",
    "private_settlement_outputs",
    "private_settlement_staged_locks",
    "private_settlement_receipts",
    "private_settlement_aborts",
    "proofs",
    "proof_tags",
    "proofs_by_tag",
    "contract_manifests",
    "contract_code",
    "contract_code_uploads",
    "contract_code_upload_chunks",
    "contract_instances",
    "contract_subject_bindings",
    "contract_alias_bindings",
    "smart_contract_state",
    "zk_assets",
    "elections",
    "ministry_agenda_proposals",
    "governance_proposals",
    "governance_referenda",
    "governance_locks",
    "governance_slashes",
    "parliament_attempts",
    "tle_key_sessions",
    "tle_key_session_rosters",
    "tle_key_session_lifecycles",
    "tle_active_key_session",
    "timed_ovn_evidence",
    "validator_committee_transitions",
    "global_beacon_dkg",
    "global_beacon_key_sessions",
    "global_beacon_active_session",
    "global_beacon_latest_pulse",
    "global_beacon_pulses",
)
LEAKAGE_SNAPSHOT_GENERATION_FILES = frozenset(
    {
        "snapshot.data",
        "snapshot.fast.norito",
        "snapshot.merkle.json",
        "snapshot.sha256",
        "snapshot.sig",
    }
)
LEAKAGE_STORAGE_ARCHIVE_PATH = re.compile(r"([a-z_]{1,64})/peer-([0-9]{3})/([0-9]{6})")

# The reviewed real-process harness lives at
# ``scripts/private_settlement_real_process_harness.py``. The one-shot driver
# runs fault and single-variant leakage jobs under this contract. Benchmark jobs
# use a retained session; the leakage audit compares variants. Leakage remains
# fail-closed when tcpdump, any source artifact, or any independently replayed
# packet/message/record count channel is unavailable.
HARNESS_CONTRACT: Mapping[str, Any] = {
    "version": VERSION,
    "invocation_arguments": [
        "--aps-request",
        "<request-json>",
        "--aps-response",
        "<response-json>",
        "--aps-evidence-dir",
        "<evidence-directory>",
    ],
    "request_transport": "json_file",
    "response_transport": "json_file",
    "response_required_on_success": True,
    "response_freshness": (
        "echo the per-invocation random 256-bit invocation_nonce"
    ),
    "invocation_nonce_scope": (
        "response freshness only; it must not alter the network workload or "
        "differential capture surfaces"
    ),
    "stdout_is_evidence": False,
    "undeclared_leakage_files_permitted": False,
}

FAULT_PAYLOAD_FIELDS = {
    "committee_validator_restarts",
    "maximum_simultaneously_unavailable_per_committee",
    "quorum_progress_with_one_unavailable",
    "coordinator_restarted",
    "global_node_restarted",
    "prepare_qc_normalization",
    "loss_trials",
    "phase_cut_partitions",
    "crash_recoveries",
    "atomicity",
    "all_nodes_converged",
}

FAULT_CONTROL_EVIDENCE_FILE = "fault-control.jsonl"
FAULT_OBSERVATION_EVIDENCE_FILE = "fault-observations.jsonl"
FAULT_EVIDENCE_MAX_BYTES = 64 * 1024 * 1024
FAULT_CONTINUOUS_OBSERVATION_DOMAIN_V1 = (
    b"iroha:aps-fault-continuous-observation:v1\0"
)
FAULT_CONTINUOUS_OBSERVATION_PHASE_DOMAIN_V1 = (
    b"iroha:aps-fault-continuous-observation-phase:v1\0"
)
FAULT_CONTINUOUS_EXPECTED_UNAVAILABLE_CLASS_V1 = (
    "expected_transport_unavailable"
)
FAULT_CONTINUOUS_MAX_ATTEMPTS_PER_PEER = 20_000
FAULT_STATE_COUNT_FIELDS = {
    "governance",
    "pools",
    "roots",
    "nullifiers",
    "commitments",
    "encrypted_outputs",
    "replay_markers",
    "receipts",
    "abort_markers",
    "staged_pool_heads",
    "staged_nullifiers",
    "staged_output_commitments",
    "replicated_staged_locks",
    "staged_locks",
}
FAULT_STAGED_COUNT_FIELDS = {
    "staged_pool_heads",
    "staged_nullifiers",
    "staged_output_commitments",
    "replicated_staged_locks",
    "staged_locks",
}
FAULT_LEDGER_COUNT_FIELDS = FAULT_STATE_COUNT_FIELDS - FAULT_STAGED_COUNT_FIELDS

LEAKAGE_ACCOUNT_LEFT_I105 = (
    "sorauﾛ1PｺfMﾇﾘｾﾄoﾂﾊﾔH7ZdﾘhﾚmAｸdnｳu1ｱﾄ1ｺﾋuSﾑﾀﾇﾐuHEB5DP"
)
LEAKAGE_ACCOUNT_RIGHT_I105 = (
    "sorauﾛ1NﾑﾅpﾐTm5Yfﾕ3ｦSヰﾏBｶA5ｻﾔｽｱｼDkDｸkVZBｳﾈyｽﾜヰ9NA1NP"
)
LEAKAGE_ASSET_LEFT = "4Zust3cNxfvUrJRuFjSMmNXho9rF"
LEAKAGE_ASSET_RIGHT = "7fnqfbvxnCke21nA2Zy1C3KktDdi"



class RunnerError(ValueError):
    """Raised when a campaign cannot produce trustworthy release evidence."""


class OutputPublicationError(RunnerError):
    """A validated output could not be durably written to its destination."""



def exact_fields(value: Any, expected: set[str], label: str) -> dict[str, Any]:
    """Require an object with exactly the expected field set."""

    if not isinstance(value, dict):
        raise RunnerError(f"{label} must be an object")
    actual = set(value)
    if actual != expected:
        raise RunnerError(
            f"{label} fields mismatch; missing={sorted(expected - actual)} "
            f"unknown={sorted(actual - expected)}"
        )
    return value


def require_true(value: Any, label: str) -> None:
    """Require a literal JSON true value."""

    if value is not True:
        raise RunnerError(f"{label} must be true")


def nonnegative_integer(value: Any, label: str) -> int:
    """Return a non-negative, non-boolean integer."""

    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise RunnerError(f"{label} must be a non-negative integer")
    return value


def canonical_iroha_hash_body(value: Any, label: str) -> str:
    """Return the lowercase body of one checksum-valid canonical Hash literal."""

    matched = IROHA_HASH_LITERAL.fullmatch(value) if isinstance(value, str) else None
    if matched is None:
        raise RunnerError(f"{label} is not a canonical Iroha hash literal")
    body = matched.group(1)
    # Match norito::literal::crc16: polynomial 0x1021, initial value 0xFFFF,
    # no reflection or final XOR, over the ASCII tag, colon and uppercase body.
    crc = binascii.crc_hqx(f"hash:{body}".encode("ascii"), 0xFFFF)
    if value[-4:] != f"{crc:04X}":
        raise RunnerError(f"{label} has an invalid Iroha hash checksum")
    return body.lower()


def positive_integer(value: Any, label: str) -> int:
    """Return a positive, non-boolean integer."""

    result = nonnegative_integer(value, label)
    if result == 0:
        raise RunnerError(f"{label} must be positive")
    return result


def bounded_integer(value: Any, minimum: int, maximum: int, label: str) -> int:
    """Return an integer inside one inclusive, non-boolean range."""

    if isinstance(value, bool) or not isinstance(value, int):
        raise RunnerError(f"{label} must be an integer")
    if value < minimum or value > maximum:
        raise RunnerError(f"{label} must be in {minimum}..={maximum}")
    return value


def finite_nonnegative(value: Any, label: str) -> float:
    """Return one finite non-negative measurement."""

    if isinstance(value, bool) or not isinstance(value, (int, float)):
        raise RunnerError(f"{label} must be numeric")
    result = float(value)
    if not math.isfinite(result) or result < 0:
        raise RunnerError(f"{label} must be finite and non-negative")
    return result


def canonical_bytes(value: Any) -> bytes:
    """Encode stable compact JSON for request and commitment bindings."""

    return json.dumps(
        value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
    ).encode("utf-8")


def object_digest(value: Any) -> str:
    """Return the SHA-256 of canonical compact JSON."""

    return hashlib.sha256(canonical_bytes(value)).hexdigest()


def strict_json_loads(value: str, label: str) -> Any:
    """Decode strict JSON, rejecting duplicate keys and non-finite constants."""

    def object_from_pairs(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
        result: dict[str, Any] = {}
        for key, item in pairs:
            if key in result:
                raise RunnerError(f"{label} contains duplicate key {key!r}")
            result[key] = item
        return result

    def reject_constant(constant: str) -> Any:
        raise RunnerError(f"{label} contains non-JSON constant {constant}")

    try:
        return json.loads(
            value,
            object_pairs_hook=object_from_pairs,
            parse_constant=reject_constant,
        )
    except json.JSONDecodeError as error:
        raise RunnerError(f"{label} is not valid JSON: {error}") from error


def write_json(path: Path, value: Any) -> None:
    """Write stable human-readable JSON with a terminal newline."""

    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )


def write_jsonl(path: Path, values: Sequence[Mapping[str, Any]]) -> None:
    """Write canonical JSON Lines without accepting an empty collection."""

    if not values:
        raise RunnerError(f"refusing to write empty JSONL evidence: {path}")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        "".join(
            json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
            + "\n"
            for value in values
        ),
        encoding="utf-8",
    )


def _open_regular_nofollow(path: Path) -> tuple[int, os.stat_result]:
    """Open one final path component without following a symbolic link."""

    flags = os.O_RDONLY | getattr(os, "O_CLOEXEC", 0)
    if hasattr(os, "O_NOFOLLOW"):
        flags |= os.O_NOFOLLOW
    try:
        descriptor = os.open(path, flags)
    except OSError as error:
        raise RunnerError(
            f"evidence path must be a readable regular non-symlink file: {path}"
        ) from error
    metadata = os.fstat(descriptor)
    if not stat.S_ISREG(metadata.st_mode):
        os.close(descriptor)
        raise RunnerError(f"evidence path must be a regular file: {path}")
    return descriptor, metadata


def file_binding(path: Path, *, relative_to: Path | None = None) -> dict[str, Any]:
    """Hash one regular non-symlink file and optionally bind its relative path."""

    descriptor, metadata = _open_regular_nofollow(path)
    digest = hashlib.sha256()
    bytes_read = 0
    with os.fdopen(descriptor, "rb") as stream:
        while chunk := stream.read(1024 * 1024):
            digest.update(chunk)
            bytes_read += len(chunk)
        final_metadata = os.fstat(stream.fileno())
    stable_fields = ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")
    if bytes_read != metadata.st_size or any(
        getattr(metadata, field) != getattr(final_metadata, field)
        for field in stable_fields
    ):
        raise RunnerError(f"evidence file changed while it was hashed: {path}")
    result: dict[str, Any] = {
        "sha256": digest.hexdigest(),
        "bytes": bytes_read,
    }
    if relative_to is not None:
        try:
            relative = path.relative_to(relative_to)
        except ValueError as error:
            raise RunnerError(f"{path} is outside {relative_to}") from error
        result["path"] = relative.as_posix()
    return result


def safe_relative_path(value: Any, label: str) -> PurePosixPath:
    """Parse a normalized relative POSIX path."""

    if not isinstance(value, str) or not value:
        raise RunnerError(f"{label} must be a non-empty relative path")
    path = PurePosixPath(value)
    if (
        path.is_absolute()
        or path.as_posix() != value
        or any(part in ("", ".", "..") for part in path.parts)
    ):
        raise RunnerError(f"{label} must be a normalized relative POSIX path")
    return path


def regular_file_under(root: Path, relative: PurePosixPath, label: str) -> Path:
    """Resolve a regular file below ``root`` without accepting symlink components."""

    try:
        canonical_root = root.resolve(strict=True)
    except OSError as error:
        raise RunnerError(f"{label} root cannot be resolved: {error}") from error
    if root.is_symlink() or not canonical_root.is_dir():
        raise RunnerError(f"{label} root must be a regular directory")
    candidate = canonical_root
    for part in relative.parts:
        candidate /= part
        if candidate.is_symlink():
            raise RunnerError(f"{label} traverses a symbolic link")
    try:
        resolved = candidate.resolve(strict=True)
    except OSError as error:
        raise RunnerError(f"{label} cannot be resolved: {error}") from error
    if not resolved.is_relative_to(canonical_root) or not resolved.is_file():
        raise RunnerError(f"{label} must be a regular file beneath its root")
    return candidate


def read_json_file(path: Path, label: str) -> Any:
    """Read one non-symlink regular file as strict UTF-8 JSON."""

    descriptor, _ = _open_regular_nofollow(path)
    try:
        with os.fdopen(descriptor, "rb") as stream:
            raw = stream.read(MAX_HARNESS_RESPONSE_BYTES + 1)
    except OSError as error:
        raise RunnerError(f"cannot read {label}: {error}") from error
    if len(raw) > MAX_HARNESS_RESPONSE_BYTES:
        raise RunnerError(f"{label} exceeds the bounded JSON size")
    try:
        text = raw.decode("utf-8")
    except UnicodeError as error:
        raise RunnerError(f"{label} is not UTF-8: {error}") from error
    return strict_json_loads(text, label)


def read_bound_json_file(
    path: Path, expected: Mapping[str, Any], label: str
) -> Any:
    """Read strict JSON whose content must retain an exact frozen binding."""

    before = file_binding(path)
    if before != dict(expected):
        raise RunnerError(f"{label} binding differs from the frozen plan")
    value = read_json_file(path, label)
    if file_binding(path) != before:
        raise RunnerError(f"{label} changed while it was read")
    return value


def minimum_signed_rs16_da_observations(participants: int) -> int:
    """Require at least one signed DA observation from every validator process."""

    if participants not in PARTICIPANTS:
        raise RunnerError("unsupported participant count for DA observation policy")
    return (participants + 1) * VALIDATORS_PER_DATASPACE


def canonical_participant_visibilities(participants: int) -> list[str]:
    """Return the release profile with one public and remaining restricted legs."""

    if (
        isinstance(participants, bool)
        or not isinstance(participants, int)
        or participants not in PARTICIPANTS
    ):
        raise RunnerError("unsupported participant count for visibility policy")
    return [PUBLIC_PARTICIPANT_VISIBILITY] + [
        RESTRICTED_PARTICIPANT_VISIBILITY
    ] * (participants - 1)


def build_canary_manifest(commit: str) -> dict[str, Any]:
    """Build two deterministic secret sets for the primary differential run."""

    if GIT_OBJECT.fullmatch(commit) is None:
        raise RunnerError("commit must be a full lowercase Git object id")
    seed = hashlib.sha256(f"{PROTOCOL}:{commit}:leakage-canaries".encode()).digest()
    tag_a = seed[:12].hex()
    tag_b = seed[12:24].hex()
    amount_a = (1 << 118) + int.from_bytes(seed[:15], "big") % (1 << 118)
    amount_b = (1 << 118) + int.from_bytes(
        hashlib.sha256(seed).digest()[:15], "big"
    ) % (1 << 118)
    if amount_b == amount_a:
        amount_b += 1
    entries = {
        "account_id": ("text", LEAKAGE_ACCOUNT_LEFT_I105),
        "account_id_variant_b": ("text", LEAKAGE_ACCOUNT_RIGHT_I105),
        "amount": ("integer", amount_a),
        "amount_variant_b": ("integer", amount_b),
        "asset_alias": ("text", f"aps-cbdc-alias-{tag_a}"),
        "asset_alias_variant_b": ("text", f"aps-cbdc-alias-{tag_b}"),
        "asset_id": ("text", LEAKAGE_ASSET_LEFT),
        "asset_id_variant_b": ("text", LEAKAGE_ASSET_RIGHT),
        "capsule": ("binary_base64", base64.b64encode(seed + seed[:16]).decode()),
        "capsule_variant_b": (
            "binary_base64",
            base64.b64encode(hashlib.sha512(seed).digest()[:48]).decode(),
        ),
        "memo": ("text", f"aps-private-memo-{tag_a}-never-public"),
        "memo_variant_b": ("text", f"aps-private-memo-{tag_b}-never-public"),
    }
    return {
        "version": VERSION,
        "canaries": [
            {"name": name, "kind": kind, "value": value}
            for name, (kind, value) in sorted(entries.items())
        ],
    }


def canaries_for_variant(
    manifest: Mapping[str, Any], variant: str
) -> list[dict[str, Any]]:
    """Select the six planted values for one side of the differential pair."""

    if variant not in ("left", "right"):
        raise RunnerError("leakage variant must be left or right")
    suffix = "" if variant == "left" else "_variant_b"
    by_name = {entry["name"]: entry for entry in manifest["canaries"]}
    selected = []
    for base in release_evidence.REQUIRED_LEAKAGE_CANARY_NAMES:
        name = f"{base}{suffix}"
        if name not in by_name:
            raise RunnerError(f"canary manifest lacks {name}")
        selected.append(dict(by_name[name]))
    return selected


def build_configuration(
    participants: int,
    *,
    seeds: Sequence[int],
    warmups: int,
    measured: int,
) -> dict[str, Any]:
    """Build the exact high-level configuration consumed by the process harness."""

    if participants not in PARTICIPANTS:
        raise RunnerError("unsupported real-process participant count")
    normalized_seeds = verify_seed_policy(seeds)
    bounded_integer(warmups, MIN_WARMUPS, MAX_WARMUPS, "warmups")
    bounded_integer(measured, MIN_MEASURED, MAX_MEASURED, "measured runs")
    return {
        "version": VERSION,
        "protocol": PROTOCOL,
        "participants": participants,
        "participant_visibilities": canonical_participant_visibilities(participants),
        "primary_paper_configuration": participants == PRIMARY_PARTICIPANTS,
        "execution": {
            "rayon_worker_threads": RAYON_WORKER_THREADS,
            "validator_worker_threads": VALIDATOR_WORKER_THREADS,
            "cargo_build_jobs": CARGO_BUILD_JOBS,
            "cargo_release_codegen_units": CARGO_RELEASE_CODEGEN_UNITS,
            "cargo_incremental": CARGO_INCREMENTAL,
        },
        "topology": {
            "global_validators": GLOBAL_VALIDATORS,
            "participant_dataspaces": list(range(participants)),
            "validators_per_dataspace": VALIDATORS_PER_DATASPACE,
            "total_validator_processes": (participants + 1)
            * VALIDATORS_PER_DATASPACE,
            "coordinator_processes": 1,
            "quorum": QUORUM,
        },
        "consensus": {
            # Each value is signed into both Global and participant lane genesis.
            "block_cadence_ms": {"benchmark": 1000, "fault": 4000, "leakage": 4000},
            "mandatory_signed_rs16_da_rbc": True,
            "minimum_signed_rs16_da_observations_per_run": (
                minimum_signed_rs16_da_observations(participants)
            ),
            "authenticated_private_settlement_route_control": True,
            "maximum_simultaneously_unavailable_per_committee": 1,
        },
        "fault_matrix": {
            "seeds": list(normalized_seeds),
            "loss_phases": list(fault_report.REQUIRED_LOSS_PHASES),
            "loss_percentages": list(fault_report.REQUIRED_LOSS_PERCENTAGES),
            "phase_cuts": list(fault_report.REQUIRED_PHASE_CUTS),
            "crash_boundaries": list(fault_report.REQUIRED_CRASH_BOUNDARIES),
            "restart_one_validator_in_each_dataspace": True,
            "restart_coordinator": True,
            "restart_global_node": True,
            "continuous_atomicity_checks": True,
            "prepare_qc_normalization": {
                "first_signer_subset": [0, 1, 2],
                "second_signer_subset": [0, 1, 3],
                "accept_equivalent_subsets_only_for_identical_body": True,
                "bind_authority_indices": True,
                "bind_every_signed_body": True,
                "reject_changed_certified_body": True,
            },
        },
        "benchmark": {
            "profiles": list(PROFILES),
            "warmups_per_session": warmups,
            "network_lifecycle": "one_retained_network_per_profile_participants_seed",
            "prefunding_policy": "session_union_of_disjoint_attempts",
            "measured_bundles_per_profile": measured,
            "seeds": list(normalized_seeds),
            "serial_execution": True,
            "stages_private": list(benchmark_report.REQUIRED_PRIVATE_STAGES),
            "stages_transparent_control": ["global_finality", "end_to_end"],
            "resources": list(benchmark_report.RESOURCE_FIELDS),
        },
        "leakage": {
            "enabled": participants == PRIMARY_PARTICIPANTS,
            "differential_variants": ["left", "right"],
            "capture_surfaces": sorted(SURFACE_FILES),
            "traffic_count_channels": list(leakage_audit.REQUIRED_COUNT_CHANNELS),
            "only_secret_fields_change": True,
        },
    }


def job_with_id(value: Mapping[str, Any]) -> dict[str, Any]:
    """Attach a deterministic request id to a job description."""

    body = dict(value)
    request_id = object_digest(body)
    return {"request_id": request_id, **body}


def benchmark_session_plan(
    configuration_sha256: Mapping[int, str], seeds: Sequence[int], warmups: int, measured: int,
) -> dict[str, list[dict[str, Any]]]:
    """Use the canonical per-network planner and fixed shared policy manifests."""
    policy_digests = {
        n: object_digest(attempt_accounting.build_benchmark_workload_policy(n)) for n in PARTICIPANTS
    }
    try:
        return attempt_accounting.build_benchmark_session_plan(
            configuration_sha256, seeds, policy_digests,
            warmups_per_session=warmups, measured_per_profile=measured,
        )
    except attempt_accounting.AccountingError as error:
        raise RunnerError("invalid persistent benchmark session plan") from error


def publish_workload_manifests(root: Path) -> list[dict[str, Any]]:
    """Retain exact canonical policy bytes before the campaign plan is sealed."""
    (root / "workloads").mkdir(mode=0o700)
    with session_control.RecordDirectory(root) as records:
        return [{"participants": n, **records.publish(
            f"workloads/n{n}.json",
            session_control.canonical(attempt_accounting.build_benchmark_workload_policy(n)),
        )} for n in PARTICIPANTS]


def validate_workload_manifests(value: Any, root: Path) -> dict[int, str]:
    """Authenticate every policy file and its exact topology-specific derivation."""
    if type(value) is not list or len(value) != len(PARTICIPANTS):
        raise RunnerError("workload policy manifest inventory is incomplete")
    digests = {}
    for participants, item in zip(PARTICIPANTS, value):
        row = exact_fields(item, {"participants", "path", "sha256", "bytes"}, "workload manifest")
        if type(row["participants"]) is not int or row["participants"] != participants:
            raise RunnerError("workload policy inventory is substituted or reordered")
        if row["path"] != f"workloads/n{participants}.json":
            raise RunnerError("workload policy does not use its canonical locator")
        expected = session_control.canonical(attempt_accounting.build_benchmark_workload_policy(participants))
        binding = {"sha256": hashlib.sha256(expected).hexdigest(), "bytes": len(expected)}
        if {key: row[key] for key in binding} != binding:
            raise RunnerError("workload policy binding differs from the canonical policy")
        path = regular_file_under(root, safe_relative_path(row["path"], "workload policy path"), "workload policy")
        document = read_bound_json_file(path, binding, "workload policy")
        if session_control.canonical(document) != expected:
            raise RunnerError("workload policy bytes differ from the canonical policy")
        digests[participants] = binding["sha256"]
    return digests

def build_jobs(
    configuration_sha256: Mapping[int, str],
    seeds: Sequence[int],
    warmups: int,
    measured: int,
    canary_manifest: Mapping[str, Any],
) -> list[dict[str, Any]]:
    """Build the canonical full release job matrix."""

    jobs: list[dict[str, Any]] = []
    for participants in PARTICIPANTS:
        for run, seed in enumerate(seeds):
            jobs.append(
                job_with_id(
                    {
                        "kind": "fault",
                        "participants": participants,
                        "seed": seed,
                        "run": run,
                        "configuration_sha256": configuration_sha256[participants],
                    }
                )
            )
    jobs.extend(benchmark_session_plan(configuration_sha256, seeds, warmups, measured)["jobs"])
    for variant in ("left", "right"):
        injected = canaries_for_variant(canary_manifest, variant)
        jobs.append(
            job_with_id(
                {
                    "kind": "leakage",
                    "participants": PRIMARY_PARTICIPANTS,
                    "seed": seeds[0],
                    "run": 0,
                    "variant": variant,
                    "canary_names": [entry["name"] for entry in injected],
                    "canary_commitments": {
                        entry["name"]: object_digest(entry) for entry in injected
                    },
                    "configuration_sha256": configuration_sha256[
                        PRIMARY_PARTICIPANTS
                    ],
                }
            )
        )
    if len({job["request_id"] for job in jobs}) != len(jobs):
        raise RunnerError("job matrix contains a duplicate request identity")
    return jobs


def verify_seed_policy(seeds: Sequence[int]) -> tuple[int, ...]:
    """Require a canonical set of at least ten randomized campaign seeds."""

    if len(seeds) < MIN_FAULT_SEEDS:
        raise RunnerError(f"at least {MIN_FAULT_SEEDS} seeds are required")
    if len(seeds) > MAX_FAULT_SEEDS:
        raise RunnerError(f"at most {MAX_FAULT_SEEDS} seeds are permitted")
    if any(
        isinstance(seed, bool)
        or not isinstance(seed, int)
        or seed < 0
        or seed > MAX_SEED
        for seed in seeds
    ):
        raise RunnerError("seeds must be unsigned 64-bit integers")
    if list(seeds) != sorted(set(seeds)):
        raise RunnerError("seeds must be unique and sorted")
    return tuple(seeds)


def verify_source_checkout(source_root: Path, commit: str) -> None:
    """Require the exact clean release checkout before planning or execution."""

    try:
        head = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=source_root,
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
        dirty = subprocess.run(
            ["git", "status", "--porcelain=v1", "--untracked-files=all"],
            cwd=source_root,
            check=True,
            capture_output=True,
            text=True,
        ).stdout
        git_dir = Path(
            subprocess.run(
                ["git", "rev-parse", "--absolute-git-dir"],
                cwd=source_root,
                check=True,
                capture_output=True,
                text=True,
            ).stdout.strip()
        )
        git_paths = {
            name: git_dir / name
            for name in (
                "MERGE_HEAD",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
                "rebase-merge",
                "rebase-apply",
            )
        }
    except (OSError, subprocess.CalledProcessError) as error:
        raise RunnerError(f"cannot authenticate source checkout: {error}") from error
    if head != commit:
        raise RunnerError(f"source checkout is {head}, expected {commit}")
    if dirty:
        raise RunnerError("source checkout must be completely clean")
    active_operations = sorted(
        name for name, candidate in git_paths.items() if candidate.exists()
    )
    if active_operations:
        raise RunnerError(
            f"source checkout has active Git operations: {active_operations}"
        )


def verify_harness(path: Path) -> dict[str, Any]:
    """Authenticate one executable, regular, non-symlink harness file."""

    if path.is_symlink() or not path.is_file() or not os.access(path, os.X_OK):
        raise RunnerError("harness must be an executable regular non-symlink file")
    return file_binding(path)


def require_external_output(output_dir: Path, source_root: Path) -> None:
    """Keep generated evidence outside the clean release checkout."""

    source = source_root.resolve(strict=True)
    candidate = output_dir.resolve(strict=False)
    if candidate == source or candidate.is_relative_to(source):
        raise RunnerError(
            "plan and evidence outputs must live outside the clean source checkout"
        )


def validate_benchmark_baseline(value: Any, label: str) -> dict[str, Any]:
    """Require a passing strict benchmark report before using it as a baseline."""

    record = exact_fields(
        value,
        {
            "version",
            "protocol",
            "commit",
            "environment",
            "requirements",
            "profiles",
            "accounting",
            "regressions",
            "passed", "method", "input_sha256", "paired_profiles",
            "statistical_qualification_passed", "unconditional_quantiles",
        },
        label,
    )
    if (
        record["version"] != VERSION
        or record["protocol"] != PROTOCOL
        or GIT_OBJECT.fullmatch(record["commit"] or "") is None
        or record["regressions"] != []
        or record["passed"] is not True
    ):
        raise RunnerError(f"{label} must be a passing V1 benchmark report")
    try:
        benchmark_report.validate_report_accounting(record, label)
    except benchmark_report.EvidenceError as error:
        raise RunnerError(f"{label} accounting is invalid: {error}") from error
    return record



def benchmark_deadline_policy(timeout_seconds: int) -> dict[str, Any]:
    """Freeze the outer budget and the seven current 300-second Rust deadlines."""

    if type(timeout_seconds) is not int or not 1 <= timeout_seconds <= ((1 << 64) - 1) // 1000:
        raise RunnerError("benchmark timeout must be bounded positive integer seconds")
    return {
        "timeout_scope": attempt_accounting.TIMEOUT_SCOPE,
        "outer_timeout_ms": timeout_seconds * 1000,
        "rust_deadline_budgets_ms": {stage: 300_000 for stage in sorted(attempt_accounting.DEADLINE_STAGES)},
    }


def register_benchmark_scope(
    output: Path, *, source_root: Path, campaign_plans: Mapping[str, Path],
) -> Path:
    """Register every intended campaign and plan before any durable attempt starts.

    A scope is immutable and complete at registration. Repeated campaigns must
    be named here up front; a later reduced scope cannot authenticate these
    attempts because each durable start binds the exact registration digest.
    """

    require_external_output(output, source_root)
    if not campaign_plans:
        raise RunnerError("scope must register at least one campaign")
    registrations = []
    identity = None
    for campaign_id, path in sorted(campaign_plans.items()):
        if not isinstance(campaign_id, str) or re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,63}", campaign_id) is None:
            raise RunnerError("campaign id must be a bounded lowercase path component")
        before = file_binding(path)
        plan, _ = load_plan(path)
        if file_binding(path) != before:
            raise RunnerError("plan changed during scope registration")
        current_identity = (plan["commit"], plan["hardware"], plan["benchmark_accounting"])
        if identity is not None and identity != current_identity:
            raise RunnerError("registered campaigns must share source, hardware and deadlines")
        identity = current_identity
        registrations.append({"campaign_id": campaign_id, "plan": before})
    assert identity is not None
    scope = {
        "version": VERSION, "protocol": PROTOCOL, "scope_id": os.urandom(32).hex(),
        "previous_scope_sha256": None, "registered_ns": time.time_ns(),
        "stopping_policy": "fail_fast", "deadline_policy": identity[2],
        "campaigns": registrations,
    }
    output.parent.mkdir(parents=True, exist_ok=True)
    private_record(output, scope)
    return output


def load_benchmark_scope(
    path: Path, *, campaign_id: str, plan_binding: Mapping[str, Any],
    deadline_policy: Mapping[str, Any],
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Authenticate a registration and select its exact named frozen plan."""

    binding = file_binding(path)
    scope = read_bound_json_file(path, binding, "benchmark scope")
    exact_fields(scope, {"version", "protocol", "scope_id", "previous_scope_sha256", "registered_ns",
                         "stopping_policy", "deadline_policy", "campaigns"}, "benchmark scope")
    if (type(scope["version"]) is not int or scope["version"] != VERSION
            or scope["protocol"] != PROTOCOL or scope["previous_scope_sha256"] is not None
            or not isinstance(scope["scope_id"], str) or SHA256.fullmatch(scope["scope_id"]) is None or scope["scope_id"] == "0" * 64
            or type(scope["registered_ns"]) is not int or scope["registered_ns"] <= 0
            or scope["registered_ns"] > time.time_ns()
            or scope["stopping_policy"] != "fail_fast" or scope["deadline_policy"] != deadline_policy
            or not isinstance(scope["campaigns"], list) or not scope["campaigns"]):
        raise RunnerError("benchmark scope registration is invalid")
    seen = set()
    selected = None
    for item in scope["campaigns"]:
        row = exact_fields(item, {"campaign_id", "plan"}, "registered campaign")
        name = row["campaign_id"]
        if not isinstance(name, str) or re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,63}", name) is None or name in seen:
            raise RunnerError("registered campaign identity is invalid or duplicated")
        seen.add(name)
        record = exact_fields(row["plan"], {"sha256", "bytes"}, "registered plan")
        if not isinstance(record["sha256"], str) or SHA256.fullmatch(record["sha256"]) is None:
            raise RunnerError("registered plan digest is invalid")
        positive_integer(record["bytes"], "registered plan bytes")
        if name == campaign_id:
            selected = record
    if [row["campaign_id"] for row in scope["campaigns"]] != sorted(seen):
        raise RunnerError("registered campaigns are not in canonical order")
    if selected != dict(plan_binding):
        raise RunnerError("campaign does not bind this frozen plan in the registered scope")
    return scope, binding


def create_plan(
    output_dir: Path,
    *,
    source_root: Path,
    commit: str,
    harness: Path,
    hardware_description: Path,
    seeds: Sequence[int],
    warmups: int,
    measured: int,
    bootstrap_iterations: int,
    benchmark_baseline: Path | None,
    timeout_seconds: int = DEFAULT_HARNESS_TIMEOUT_SECONDS,
) -> Path:
    """Freeze a complete deterministic campaign plan atomically."""

    if output_dir.exists():
        raise RunnerError(f"plan output already exists: {output_dir}")
    require_external_output(output_dir, source_root)
    if GIT_OBJECT.fullmatch(commit) is None:
        raise RunnerError("commit must be a full lowercase Git object id")
    normalized_seeds = verify_seed_policy(seeds)
    bounded_integer(warmups, MIN_WARMUPS, MAX_WARMUPS, "warmups")
    bounded_integer(measured, MIN_MEASURED, MAX_MEASURED, "measured runs")
    bounded_integer(
        bootstrap_iterations,
        MIN_BOOTSTRAP_ITERATIONS,
        MAX_BOOTSTRAP_ITERATIONS,
        "bootstrap iterations",
    )
    verify_source_checkout(source_root, commit)
    harness_binding = verify_harness(harness)
    hardware_profile_sha256 = release_evidence._validate_hardware_description(
        hardware_description, commit=commit
    )
    if hardware_description.is_symlink() or not hardware_description.is_file():
        raise RunnerError("hardware description must be a regular non-symlink file")
    hardware_binding = file_binding(hardware_description)
    baseline_binding = None
    if benchmark_baseline is not None:
        if benchmark_baseline.is_symlink() or not benchmark_baseline.is_file():
            raise RunnerError("benchmark baseline must be a regular non-symlink file")
        document = read_json_file(benchmark_baseline, "benchmark baseline")
        validate_benchmark_baseline(document, "benchmark baseline")
        baseline_binding = file_binding(benchmark_baseline)

    parent = output_dir.parent.resolve()
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="aps-plan-", dir=parent) as temporary:
        root = Path(temporary)
        hardware_target = root / "hardware-description-v1.json"
        copy_bound_file(
            hardware_description, hardware_target, expected=hardware_binding
        )
        release_evidence._validate_hardware_description(hardware_target, commit=commit)
        baseline_reference = None
        if benchmark_baseline is not None and baseline_binding is not None:
            baseline_target = root / "benchmark-baseline-v1.json"
            copy_bound_file(
                benchmark_baseline, baseline_target, expected=baseline_binding
            )
            validate_benchmark_baseline(
                read_json_file(baseline_target, "benchmark baseline"),
                "benchmark baseline",
            )
            baseline_reference = {
                "path": baseline_target.relative_to(root).as_posix(),
                **baseline_binding,
            }
        canary_manifest = build_canary_manifest(commit)
        canary_target = root / "canary-manifest-v1.json"
        write_json(canary_target, canary_manifest)
        canary_binding = file_binding(canary_target)

        configurations = []
        configuration_digests: dict[int, str] = {}
        for participants in PARTICIPANTS:
            path = root / "configurations" / f"n{participants}.json"
            write_json(
                path,
                build_configuration(
                    participants,
                    seeds=normalized_seeds,
                    warmups=warmups,
                    measured=measured,
                ),
            )
            binding = file_binding(path, relative_to=root)
            configuration_digests[participants] = binding["sha256"]
            configurations.append(
                {
                    "participants": participants,
                    "validators_per_dataspace": VALIDATORS_PER_DATASPACE,
                    "quorum": QUORUM,
                    "mandatory_signed_rs16_da_rbc": True,
                    **binding,
                }
            )
        configuration_manifest = {
            "version": VERSION,
            "protocol": PROTOCOL,
            "commit": commit,
            "configurations": configurations,
            "passed": True,
        }
        configuration_manifest_path = root / "configuration-manifest-v1.json"
        write_json(configuration_manifest_path, configuration_manifest)

        workload_manifests = publish_workload_manifests(root)
        validate_workload_manifests(workload_manifests, root)
        benchmark_sessions = benchmark_session_plan(
            configuration_digests, normalized_seeds, warmups, measured,
        )["sessions"]
        jobs = build_jobs(
            configuration_digests,
            normalized_seeds,
            warmups,
            measured,
            canary_manifest,
        )
        validate_campaign_timeout(jobs, timeout_seconds)
        plan = {
            "workload_manifests": workload_manifests,
            "benchmark_sessions": benchmark_sessions,
            "benchmark_accounting": benchmark_deadline_policy(timeout_seconds),
            "version": VERSION,
            "protocol": PROTOCOL,
            "commit": commit,
            "worktree_clean": True,
            "publication_evidence": False,
            "execution_required": True,
            "harness": {
                "sha256": harness_binding["sha256"],
                "bytes": harness_binding["bytes"],
            },
            "harness_contract": dict(HARNESS_CONTRACT),
            "benchmark_baseline": baseline_reference,
            "hardware": {
                "path": hardware_target.relative_to(root).as_posix(),
                "profile_sha256": hardware_profile_sha256,
                **file_binding(hardware_target),
            },
            "canary_manifest": {
                "path": canary_target.relative_to(root).as_posix(),
                **canary_binding,
            },
            "configuration_manifest": {
                "path": configuration_manifest_path.relative_to(root).as_posix(),
                **file_binding(configuration_manifest_path),
            },
            "requirements": {
                "participants": list(PARTICIPANTS),
                "primary_participants": PRIMARY_PARTICIPANTS,
                "validators_per_dataspace": VALIDATORS_PER_DATASPACE,
                "quorum": QUORUM,
                "seeds": list(normalized_seeds),
                "warmups": warmups,
                "measured": measured,
                "bootstrap_iterations": bootstrap_iterations,
                "loss_phases": list(fault_report.REQUIRED_LOSS_PHASES),
                "loss_percentages": list(fault_report.REQUIRED_LOSS_PERCENTAGES),
                "phase_cuts": list(fault_report.REQUIRED_PHASE_CUTS),
                "crash_boundaries": list(fault_report.REQUIRED_CRASH_BOUNDARIES),
                "capture_surfaces": sorted(SURFACE_FILES),
                "traffic_count_channels": list(
                    leakage_audit.REQUIRED_COUNT_CHANNELS
                ),
            },
            "jobs": jobs,
        }
        write_json(root / "run-plan-v1.json", plan)
        if verify_harness(harness) != harness_binding:
            raise RunnerError("harness executable changed while the plan was frozen")
        verify_source_checkout(source_root, commit)
        root.rename(output_dir)
    return output_dir / "run-plan-v1.json"


def load_plan(path: Path) -> tuple[dict[str, Any], Path]:
    """Load and authenticate a frozen plan and every bound input file."""

    if path.is_symlink() or not path.is_file():
        raise RunnerError("plan must be a regular non-symlink file")
    root = path.parent.resolve(strict=True)
    initial_plan_binding = file_binding(path)
    plan = read_json_file(path, "plan")
    if file_binding(path) != initial_plan_binding:
        raise RunnerError("plan changed while it was read")
    expected = {
        "version",
        "protocol",
        "commit",
        "worktree_clean",
        "publication_evidence",
        "execution_required",
        "harness",
        "harness_contract",
        "benchmark_accounting",
        "benchmark_baseline",
        "workload_manifests",
        "benchmark_sessions",
        "hardware",
        "canary_manifest",
        "configuration_manifest",
        "requirements",
        "jobs",
    }
    exact_fields(plan, expected, "plan")
    if (
        plan["version"] != VERSION
        or plan["protocol"] != PROTOCOL
        or GIT_OBJECT.fullmatch(plan["commit"] or "") is None
        or plan["worktree_clean"] is not True
        or plan["publication_evidence"] is not False
        or plan["execution_required"] is not True
    ):
        raise RunnerError("plan header is invalid")
    harness_record = exact_fields(
        plan["harness"], {"sha256", "bytes"}, "plan.harness"
    )
    if (
        not isinstance(harness_record["sha256"], str)
        or SHA256.fullmatch(harness_record["sha256"]) is None
        or harness_record["sha256"] == "0" * 64
    ):
        raise RunnerError("plan.harness.sha256 is invalid")
    positive_integer(harness_record["bytes"], "plan.harness.bytes")
    if plan["harness_contract"] != HARNESS_CONTRACT:
        raise RunnerError("plan uses an unsupported harness contract")
    policy = plan["benchmark_accounting"]
    if not isinstance(policy, dict) or type(policy.get("outer_timeout_ms")) is not int:
        raise RunnerError("plan benchmark deadline policy is malformed")
    budget = policy["outer_timeout_ms"]
    if budget % 1000 or policy != benchmark_deadline_policy(budget // 1000):
        raise RunnerError("plan benchmark deadline policy differs from the current Rust contract")
    validate_campaign_timeout(plan["jobs"], budget // 1000)
    requirements = exact_fields(
        plan["requirements"],
        {
            "participants",
            "primary_participants",
            "validators_per_dataspace",
            "quorum",
            "seeds",
            "warmups",
            "measured",
            "bootstrap_iterations",
            "loss_phases",
            "loss_percentages",
            "phase_cuts",
            "crash_boundaries",
            "capture_surfaces",
            "traffic_count_channels",
        },
        "plan.requirements",
    )
    if (
        requirements["participants"] != list(PARTICIPANTS)
        or requirements["primary_participants"] != PRIMARY_PARTICIPANTS
        or requirements["validators_per_dataspace"] != VALIDATORS_PER_DATASPACE
        or requirements["quorum"] != QUORUM
        or requirements["loss_phases"] != list(fault_report.REQUIRED_LOSS_PHASES)
        or requirements["loss_percentages"]
        != list(fault_report.REQUIRED_LOSS_PERCENTAGES)
        or requirements["phase_cuts"] != list(fault_report.REQUIRED_PHASE_CUTS)
        or requirements["crash_boundaries"]
        != list(fault_report.REQUIRED_CRASH_BOUNDARIES)
        or requirements["capture_surfaces"] != sorted(SURFACE_FILES)
        or requirements["traffic_count_channels"]
        != list(leakage_audit.REQUIRED_COUNT_CHANNELS)
    ):
        raise RunnerError("plan requirement matrix is not canonical")
    seeds = verify_seed_policy(requirements["seeds"])
    bounded_integer(
        requirements["warmups"], MIN_WARMUPS, MAX_WARMUPS, "plan warmups"
    )
    bounded_integer(
        requirements["measured"],
        MIN_MEASURED,
        MAX_MEASURED,
        "plan measured runs",
    )
    bounded_integer(
        requirements["bootstrap_iterations"],
        MIN_BOOTSTRAP_ITERATIONS,
        MAX_BOOTSTRAP_ITERATIONS,
        "plan bootstrap iterations",
    )

    def check_bound_file(
        reference: Any, label: str, *, extra_fields: set[str] | None = None
    ) -> Path:
        expected_fields = {"path", "sha256", "bytes"}
        if extra_fields is not None:
            expected_fields.update(extra_fields)
        record = exact_fields(reference, expected_fields, label)
        relative = safe_relative_path(record["path"], f"{label}.path")
        candidate = regular_file_under(root, relative, label)
        actual = file_binding(candidate)
        if actual != {"sha256": record["sha256"], "bytes": record["bytes"]}:
            raise RunnerError(f"{label} binding differs from the frozen plan")
        return candidate

    hardware = check_bound_file(
        plan["hardware"], "plan.hardware", extra_fields={"profile_sha256"}
    )
    canary_path = check_bound_file(plan["canary_manifest"], "plan.canary_manifest")
    configuration_manifest_path = check_bound_file(
        plan["configuration_manifest"], "plan.configuration_manifest"
    )
    if plan["benchmark_baseline"] is not None:
        baseline_path = check_bound_file(
            plan["benchmark_baseline"], "plan.benchmark_baseline"
        )
        baseline_document = read_bound_json_file(
            baseline_path,
            {
                "sha256": plan["benchmark_baseline"]["sha256"],
                "bytes": plan["benchmark_baseline"]["bytes"],
            },
            "benchmark baseline",
        )
        validate_benchmark_baseline(baseline_document, "benchmark baseline")
    hardware_profile_sha256 = release_evidence._validate_hardware_description(
        hardware, commit=plan["commit"]
    )
    if (
        not isinstance(plan["hardware"]["profile_sha256"], str)
        or SHA256.fullmatch(plan["hardware"]["profile_sha256"]) is None
        or plan["hardware"]["profile_sha256"] != hardware_profile_sha256
    ):
        raise RunnerError("hardware profile digest differs from the frozen plan")
    canary_manifest = read_bound_json_file(
        canary_path,
        {
            "sha256": plan["canary_manifest"]["sha256"],
            "bytes": plan["canary_manifest"]["bytes"],
        },
        "canary manifest",
    )
    if canary_manifest != build_canary_manifest(plan["commit"]):
        raise RunnerError("canary manifest differs from the canonical commit binding")
    leakage_audit.load_canaries(canary_path)
    if file_binding(canary_path) != {
        "sha256": plan["canary_manifest"]["sha256"],
        "bytes": plan["canary_manifest"]["bytes"],
    }:
        raise RunnerError("canary manifest changed while it was validated")
    configuration_manifest = read_bound_json_file(
        configuration_manifest_path,
        {
            "sha256": plan["configuration_manifest"]["sha256"],
            "bytes": plan["configuration_manifest"]["bytes"],
        },
        "configuration manifest",
    )
    exact_fields(
        configuration_manifest,
        {"version", "protocol", "commit", "configurations", "passed"},
        "configuration manifest",
    )
    if (
        configuration_manifest["version"] != VERSION
        or configuration_manifest["protocol"] != PROTOCOL
        or configuration_manifest["commit"] != plan["commit"]
        or configuration_manifest["passed"] is not True
    ):
        raise RunnerError("configuration manifest header is invalid")
    rows = configuration_manifest["configurations"]
    if not isinstance(rows, list) or len(rows) != len(PARTICIPANTS):
        raise RunnerError("configuration manifest does not cover the canonical matrix")
    participant_order = []
    for index, row in enumerate(rows):
        if not isinstance(row, dict):
            raise RunnerError(f"configuration[{index}] must be an object")
        participant_order.append(row.get("participants"))
    if participant_order != list(PARTICIPANTS):
        raise RunnerError("configuration manifest is reordered")
    configuration_digests: dict[int, str] = {}
    for index, row in enumerate(rows):
        record = exact_fields(
            row,
            {
                "participants",
                "validators_per_dataspace",
                "quorum",
                "mandatory_signed_rs16_da_rbc",
                "path",
                "sha256",
                "bytes",
            },
            f"configuration[{index}]",
        )
        if (
            record["participants"] not in PARTICIPANTS
            or record["validators_per_dataspace"] != VALIDATORS_PER_DATASPACE
            or record["quorum"] != QUORUM
            or record["mandatory_signed_rs16_da_rbc"] is not True
        ):
            raise RunnerError(f"configuration[{index}] weakens the release topology")
        config_path = regular_file_under(
            root,
            safe_relative_path(record["path"], "configuration.path"),
            f"configuration[{index}]",
        )
        if file_binding(config_path) != {
            "sha256": record["sha256"],
            "bytes": record["bytes"],
        }:
            raise RunnerError("configuration binding differs from the frozen plan")
        configuration_document = read_bound_json_file(
            config_path,
            {"sha256": record["sha256"], "bytes": record["bytes"]},
            f"configuration[{index}]",
        )
        expected_configuration = build_configuration(
            record["participants"],
            seeds=seeds,
            warmups=requirements["warmups"],
            measured=requirements["measured"],
        )
        if configuration_document != expected_configuration:
            raise RunnerError(
                f"configuration[{index}] differs from the canonical profile"
            )
        configuration_digests[record["participants"]] = record["sha256"]
    validate_workload_manifests(plan["workload_manifests"], root)
    expected_sessions = benchmark_session_plan(
        configuration_digests, seeds, requirements["warmups"], requirements["measured"],
    )["sessions"]
    if canonical_bytes(plan["benchmark_sessions"]) != canonical_bytes(expected_sessions):
        raise RunnerError("benchmark session descriptors differ from the canonical planner")
    expected_jobs = build_jobs(
        configuration_digests,
        seeds,
        requirements["warmups"],
        requirements["measured"],
        canary_manifest,
    )
    if plan["jobs"] != expected_jobs:
        raise RunnerError("plan job matrix is incomplete, reordered, or altered")
    return plan, root


def expected_process_inventory_keys(
    participants: int,
) -> list[tuple[str, Any, Any]]:
    """Return canonical coordinator/global/participant process roles."""

    if participants not in PARTICIPANTS:
        raise RunnerError("process inventory uses an unsupported participant count")
    expected = [("coordinator", None, None)]
    expected.extend(
        ("global_validator", None, validator)
        for validator in range(GLOBAL_VALIDATORS)
    )
    expected.extend(
        ("dataspace_validator", dataspace, validator)
        for dataspace in range(participants)
        for validator in range(VALIDATORS_PER_DATASPACE)
    )
    return expected


def validate_process_inventory(
    value: Any, *, participants: int, commit: str, label: str
) -> None:
    """Require positive, healthy real-process identities for the exact topology."""

    if not isinstance(value, list):
        raise RunnerError(f"{label} must be a list")
    expected = expected_process_inventory_keys(participants)
    if len(value) != len(expected):
        raise RunnerError(
            f"{label} process topology mismatch; expected {len(expected)} rows"
        )
    pids: set[int] = set()
    validator_digests: set[str] = set()
    for index, item in enumerate(value):
        row = exact_fields(
            item,
            {
                "role",
                "dataspace_ordinal",
                "validator_ordinal",
                "pid",
                "executable_sha256",
                "revision",
                "health_observed",
            },
            f"{label}[{index}]",
        )
        identity = (
            row["role"],
            row["dataspace_ordinal"],
            row["validator_ordinal"],
        )
        if identity != expected[index]:
            raise RunnerError(
                f"{label} is incomplete, non-canonical, or reordered at row "
                f"{index}: expected {expected[index]!r}, got {identity!r}"
            )
        pid = positive_integer(row["pid"], f"{label}[{index}].pid")
        if pid in pids:
            raise RunnerError(f"{label} reuses PID {pid}")
        pids.add(pid)
        digest = row["executable_sha256"]
        if (
            not isinstance(digest, str)
            or SHA256.fullmatch(digest) is None
            or digest == "0" * 64
        ):
            raise RunnerError(f"{label}[{index}].executable_sha256 is invalid")
        if row["role"] != "coordinator":
            validator_digests.add(digest)
        if row["revision"] != commit:
            raise RunnerError(f"{label}[{index}] used a different source revision")
        require_true(row["health_observed"], f"{label}[{index}].health_observed")
    if len(validator_digests) != 1:
        raise RunnerError(f"{label} used different validator executable builds")


def validate_common_response(
    response: Any,
    *,
    plan: Mapping[str, Any],
    job: Mapping[str, Any],
) -> dict[str, Any]:
    """Validate the common real-process response envelope."""

    record = exact_fields(response, COMMON_RESPONSE_FIELDS, "harness response")
    invocation_nonce = job.get("invocation_nonce")
    if (
        not isinstance(invocation_nonce, str)
        or SHA256.fullmatch(invocation_nonce) is None
        or invocation_nonce == "0" * 64
    ):
        raise RunnerError("job lacks a valid per-invocation freshness nonce")
    if (
        record["version"] != VERSION
        or record["protocol"] != PROTOCOL
        or record["request_id"] != job["request_id"]
        or record["invocation_nonce"] != invocation_nonce
        or record["kind"] != job["kind"]
        or record["commit"] != plan["commit"]
        or record["hardware_sha256"] != plan["hardware"]["sha256"]
        or record["hardware_profile_sha256"]
        != plan["hardware"]["profile_sha256"]
        or record["configuration_sha256"] != job["configuration_sha256"]
        or record["participants"] != job["participants"]
    ):
        raise RunnerError("harness response does not bind the frozen request")
    require_true(record["passed"], "harness response.passed")
    require_true(
        record["mandatory_signed_rs16_da_rbc"],
        "harness response.mandatory_signed_rs16_da_rbc",
    )
    observations = bounded_integer(
        record["signed_rs16_da_observations"],
        1,
        MAX_OBSERVATION_COUNT,
        "harness response.signed_rs16_da_observations",
    )
    minimum_observations = minimum_signed_rs16_da_observations(
        job["participants"]
    )
    if observations < minimum_observations:
        raise RunnerError(
            "harness response.signed_rs16_da_observations must cover every "
            f"validator process (minimum {minimum_observations})"
        )
    require_true(
        record["authenticated_private_settlement_route_control"],
        "harness response.authenticated_private_settlement_route_control",
    )
    validate_process_inventory(
        record["process_inventory"],
        participants=job["participants"],
        commit=plan["commit"],
        label="harness response.process_inventory",
    )
    return record


def validate_prepare_qc_normalization(value: Any, label: str) -> None:
    """Require positive and negative evidence for quorum-equivalent QC encoding."""

    record = exact_fields(
        value,
        {
            "first_signer_subset",
            "second_signer_subset",
            "certified_body_sha256",
            "first_qc_sha256",
            "second_qc_sha256",
            "first_normalized_barrier_sha256",
            "second_normalized_barrier_sha256",
            "equivalent_subsets_accepted",
            "changed_body_rejected",
            "authority_index_binding_verified",
            "signed_body_binding_verified",
        },
        label,
    )
    if record["first_signer_subset"] != [0, 1, 2] or record[
        "second_signer_subset"
    ] != [0, 1, 3]:
        raise RunnerError(f"{label} must exercise two distinct valid 3-of-4 subsets")
    digest_fields = (
        "certified_body_sha256",
        "first_qc_sha256",
        "second_qc_sha256",
        "first_normalized_barrier_sha256",
        "second_normalized_barrier_sha256",
    )
    for field in digest_fields:
        digest = record[field]
        if (
            not isinstance(digest, str)
            or SHA256.fullmatch(digest) is None
            or digest == "0" * 64
        ):
            raise RunnerError(f"{label}.{field} must be a non-zero SHA-256")
    if record["first_qc_sha256"] == record["second_qc_sha256"]:
        raise RunnerError(f"{label} did not observe distinct QC encodings")
    if (
        record["first_normalized_barrier_sha256"]
        != record["second_normalized_barrier_sha256"]
    ):
        raise RunnerError(f"{label} did not normalize quorum-equivalent QCs")
    for field in (
        "equivalent_subsets_accepted",
        "changed_body_rejected",
        "authority_index_binding_verified",
        "signed_body_binding_verified",
    ):
        require_true(record[field], f"{label}.{field}")


def read_bound_jsonl_file(path: Path, label: str) -> tuple[list[dict[str, Any]], dict[str, Any]]:
    """Read one stable, bounded, non-empty strict JSONL evidence file."""

    descriptor, metadata = _open_regular_nofollow(path)
    if metadata.st_size <= 0 or metadata.st_size > FAULT_EVIDENCE_MAX_BYTES:
        os.close(descriptor)
        raise RunnerError(f"{label} must be non-empty and at most {FAULT_EVIDENCE_MAX_BYTES} bytes")
    try:
        with os.fdopen(descriptor, "rb") as stream:
            raw = stream.read(FAULT_EVIDENCE_MAX_BYTES + 1)
            final_metadata = os.fstat(stream.fileno())
    except OSError as error:
        raise RunnerError(f"cannot read {label}: {error}") from error
    stable_fields = ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")
    if len(raw) != metadata.st_size or len(raw) > FAULT_EVIDENCE_MAX_BYTES or any(
        getattr(metadata, field) != getattr(final_metadata, field)
        for field in stable_fields
    ):
        raise RunnerError(f"{label} changed while it was read")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise RunnerError(f"{label} is not UTF-8") from error
    if not text.endswith("\n") or any(not line for line in text.splitlines()):
        raise RunnerError(f"{label} must contain non-empty newline-terminated JSON records")
    records: list[dict[str, Any]] = []
    for index, line in enumerate(text.splitlines()):
        decoded = strict_json_loads(line, f"{label}[{index}]")
        if not isinstance(decoded, dict):
            raise RunnerError(f"{label}[{index}] must be an object")
        records.append(decoded)
    if not records:
        raise RunnerError(f"{label} must contain at least one record")
    return records, {"sha256": hashlib.sha256(raw).hexdigest(), "bytes": len(raw)}


def _decode_bound_evidence_json_hex(value: Any, label: str) -> tuple[bytes, dict[str, Any]]:
    """Decode one bounded canonical JSON byte transcript represented as lowercase hex."""

    if (
        not isinstance(value, str)
        or not value
        or len(value) > 2 * 1024 * 1024
        or len(value) % 2
        or any(character not in "0123456789abcdef" for character in value)
    ):
        raise RunnerError(f"{label} must be non-empty bounded lowercase hex")
    raw = bytes.fromhex(value)
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError as error:
        raise RunnerError(f"{label} is not UTF-8 JSON") from error
    decoded = strict_json_loads(text, label)
    if not isinstance(decoded, dict):
        raise RunnerError(f"{label} must decode to a JSON object")
    if canonical_bytes(decoded) != raw:
        raise RunnerError(f"{label} is not canonical compact JSON")
    return raw, decoded


def _validate_validator_restart_control(
    control: Mapping[str, Any],
    command: Mapping[str, Any],
    acknowledgement: Mapping[str, Any],
    label: str,
) -> None:
    """Bind a validator restart transcript to its peer and PID transition."""

    command = exact_fields(
        command,
        {"format_version", "revision", "operation", "peer_index", "before_pid"},
        f"{label}.command",
    )
    acknowledgement = exact_fields(
        acknowledgement,
        {
            "format_version",
            "revision",
            "command_sha256",
            "operation",
            "peer_index",
            "before_pid",
            "after_pid",
            "health_observed",
        },
        f"{label}.acknowledgement",
    )
    expected_ack_operation = {
        "stop_validator_for_quorum_progress": (
            "validator_restarted_after_quorum_progress"
        ),
        "restart_validator": "restart_validator",
        "recover_crashed_validator": "recover_crashed_validator",
    }.get(command["operation"])
    if (
        command["format_version"] != 1
        or acknowledgement["format_version"] != 1
        or positive_integer(command["revision"], f"{label}.command.revision")
        != acknowledgement["revision"]
        or acknowledgement["command_sha256"] != control["command_sha256"]
        or command["peer_index"] != control["peer_index"]
        or acknowledgement["peer_index"] != control["peer_index"]
        or command["before_pid"] != control["before_pid"]
        or acknowledgement["before_pid"] != control["before_pid"]
        or acknowledgement["after_pid"] != control["after_pid"]
        or expected_ack_operation is None
        or acknowledgement["operation"] != expected_ack_operation
        or acknowledgement["health_observed"] is not True
    ):
        raise RunnerError(f"{label} restart acknowledgement is substituted")


def _validate_coordinator_restart_control(
    control: Mapping[str, Any],
    command: Mapping[str, Any],
    acknowledgement: Mapping[str, Any],
    *,
    participants: int,
    label: str,
) -> None:
    """Bind the restartable helper to complete Prepare/Commit recovery."""

    command = exact_fields(
        command,
        {
            "format_version",
            "revision",
            "operation",
            "committee_endpoints",
            "manifest",
            "authority_catalog",
            "deltas",
            "barrier",
        },
        f"{label}.command",
    )
    acknowledgement = exact_fields(
        acknowledgement,
        {
            "format_version",
            "revision",
            "command_sha256",
            "pid",
            "operation",
            "barrier",
            "commit_certificates",
        },
        f"{label}.acknowledgement",
    )
    endpoints = command["committee_endpoints"]
    if (
        command["format_version"] != 1
        or acknowledgement["format_version"] != 1
        or positive_integer(command["revision"], f"{label}.command.revision")
        != acknowledgement["revision"]
        or command["operation"] != "recover_prepare_commit"
        or acknowledgement["operation"] != command["operation"]
        or acknowledgement["command_sha256"] != control["command_sha256"]
        or acknowledgement["pid"] != control["after_pid"]
        or not isinstance(endpoints, list)
        or len(endpoints) != participants
        or any(
            not isinstance(committee, list)
            or len(committee) != VALIDATORS_PER_DATASPACE
            or any(not isinstance(endpoint, str) or not endpoint for endpoint in committee)
            for committee in endpoints
        )
        or not isinstance(command["manifest"], dict)
        or not isinstance(command["authority_catalog"], list)
        or len(command["authority_catalog"]) != participants
        or not isinstance(command["deltas"], list)
        or len(command["deltas"]) != participants
        or command["barrier"] is not None
        or not isinstance(acknowledgement["barrier"], dict)
        or not isinstance(acknowledgement["commit_certificates"], list)
        or len(acknowledgement["commit_certificates"]) != participants
    ):
        raise RunnerError(f"{label} coordinator recovery acknowledgement is substituted")


def validate_fault_control_records(
    records: Sequence[Mapping[str, Any]],
    *,
    participants: int,
    seed: int,
    run: int,
) -> dict[str, Mapping[str, Any]]:
    """Validate exact durable command/acknowledgement bytes for every fault trial."""

    by_record: dict[str, Mapping[str, Any]] = {}
    observed_control_types: set[str] = set()
    observed_bundle_ids: set[str] = set()
    for index, item in enumerate(records):
        row = exact_fields(
            item,
            {
                "record",
                "bundle_id",
                "participants",
                "seed",
                "run",
                "collection",
                "trial_index",
                "controls",
            },
            f"fault control evidence[{index}]",
        )
        record_id = row["record"]
        if not isinstance(record_id, str) or not re.fullmatch(
            r"[a-z0-9][a-z0-9._:-]{0,127}", record_id
        ):
            raise RunnerError(f"fault control evidence[{index}].record is invalid")
        if record_id in by_record:
            raise RunnerError(f"fault control evidence reuses record {record_id}")
        bundle_id = row["bundle_id"]
        if (
            not isinstance(bundle_id, str)
            or SHA256.fullmatch(bundle_id) is None
            or bundle_id == "0" * 64
        ):
            raise RunnerError(f"fault control evidence[{index}].bundle_id is invalid")
        if bundle_id in observed_bundle_ids:
            raise RunnerError("fault control evidence reuses an APS bundle")
        observed_bundle_ids.add(bundle_id)
        if (
            row["participants"] != participants
            or row["seed"] != seed
            or row["run"] != run
            or row["collection"]
            not in {"loss_trials", "phase_cut_partitions"}
            or isinstance(row["trial_index"], bool)
            or not isinstance(row["trial_index"], int)
            or row["trial_index"] < 0
        ):
            raise RunnerError(f"fault control evidence[{index}] changes its bound job")
        controls = row["controls"]
        if not isinstance(controls, list) or not controls:
            raise RunnerError(f"fault control evidence[{index}].controls must be non-empty")
        bundle_bound = False
        for control_index, item_control in enumerate(controls):
            control = exact_fields(
                item_control,
                {
                    "control_type",
                    "peer_index",
                    "command_sha256",
                    "command_hex",
                    "acknowledgement_sha256",
                    "acknowledgement_hex",
                    "before_pid",
                    "after_pid",
                },
                f"fault control evidence[{index}].controls[{control_index}]",
            )
            control_type = control["control_type"]
            if control_type not in {
                "restricted_da",
                "prepare",
                "commit",
                "validator_restart",
                "global_restart",
                "coordinator_restart",
            }:
                raise RunnerError(
                    f"fault control evidence[{index}].controls[{control_index}] has an unknown type"
                )
            observed_control_types.add(control_type)
            peer_index = control["peer_index"]
            if (
                isinstance(peer_index, bool)
                or not isinstance(peer_index, int)
                or not 0 <= peer_index < (participants + 1) * VALIDATORS_PER_DATASPACE
            ):
                if control_type != "coordinator_restart" or peer_index is not None:
                    raise RunnerError(
                        f"fault control evidence[{index}].controls[{control_index}].peer_index is invalid"
                    )
            command, command_object = _decode_bound_evidence_json_hex(
                control["command_hex"],
                f"fault control evidence[{index}].controls[{control_index}].command_hex",
            )
            acknowledgement, acknowledgement_object = _decode_bound_evidence_json_hex(
                control["acknowledgement_hex"],
                f"fault control evidence[{index}].controls[{control_index}].acknowledgement_hex",
            )
            command_digest = hashlib.sha256(command).hexdigest()
            acknowledgement_digest = hashlib.sha256(acknowledgement).hexdigest()
            if (
                control["command_sha256"] != command_digest
                or control["acknowledgement_sha256"] != acknowledgement_digest
                or SHA256.fullmatch(command_digest) is None
                or SHA256.fullmatch(acknowledgement_digest) is None
            ):
                raise RunnerError(
                    f"fault control evidence[{index}].controls[{control_index}] digest mismatch"
                )
            acknowledged_command = acknowledgement_object.get("command_sha256")
            if acknowledged_command is not None and acknowledged_command != command_digest:
                raise RunnerError(
                    f"fault control evidence[{index}].controls[{control_index}] acknowledgement binds another command"
                )
            if control_type in {"restricted_da", "prepare", "commit"}:
                if command_object.get("bundle_id") != bundle_id:
                    raise RunnerError(
                        f"fault control evidence[{index}].controls[{control_index}] binds another APS bundle"
                    )
                bundle_bound = True
            elif control_type == "coordinator_restart":
                manifest = command_object.get("manifest")
                literal = manifest.get("bundle_id") if isinstance(manifest, dict) else None
                try:
                    literal_body = canonical_iroha_hash_body(
                        literal,
                        f"fault control evidence[{index}].controls[{control_index}].command.manifest.bundle_id",
                    )
                except RunnerError as error:
                    raise RunnerError(
                        f"fault control evidence[{index}].controls[{control_index}] coordinator recovered another APS bundle"
                    ) from error
                if literal_body != bundle_id:
                    raise RunnerError(
                        f"fault control evidence[{index}].controls[{control_index}] coordinator recovered another APS bundle"
                    )
                bundle_bound = True
            if "revision" in command_object and acknowledgement_object.get("revision") != command_object["revision"]:
                raise RunnerError(
                    f"fault control evidence[{index}].controls[{control_index}] revision mismatch"
                )
            before_pid = control["before_pid"]
            after_pid = control["after_pid"]
            for pid, suffix in ((before_pid, "before_pid"), (after_pid, "after_pid")):
                if pid is not None and (
                    isinstance(pid, bool) or not isinstance(pid, int) or pid <= 0
                ):
                    raise RunnerError(
                        f"fault control evidence[{index}].controls[{control_index}].{suffix} is invalid"
                    )
            if control_type.endswith("restart") and (
                before_pid is None or after_pid is None or before_pid == after_pid
            ):
                raise RunnerError(
                    f"fault control evidence[{index}].controls[{control_index}] lacks a genuine PID transition"
                )
            control_label = f"fault control evidence[{index}].controls[{control_index}]"
            if control_type in {"validator_restart", "global_restart"}:
                _validate_validator_restart_control(
                    control,
                    command_object,
                    acknowledgement_object,
                    control_label,
                )
            elif control_type == "coordinator_restart":
                _validate_coordinator_restart_control(
                    control,
                    command_object,
                    acknowledgement_object,
                    participants=participants,
                    label=control_label,
                )
        if not bundle_bound:
            raise RunnerError(
                f"fault control evidence[{index}] has no command bound to its APS bundle"
            )
        by_record[record_id] = row
    required_types = {
        "restricted_da",
        "prepare",
        "commit",
        "validator_restart",
        "global_restart",
        "coordinator_restart",
    }
    if not required_types.issubset(observed_control_types):
        raise RunnerError(
            "fault control evidence is missing genuine control classes: "
            f"{sorted(required_types - observed_control_types)}"
        )
    return by_record


def _decoded_control_pair(
    control: Mapping[str, Any], label: str
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Return the already hash-bound canonical command and acknowledgement."""

    _command_bytes, command = _decode_bound_evidence_json_hex(
        control["command_hex"], f"{label}.command_hex"
    )
    _ack_bytes, acknowledgement = _decode_bound_evidence_json_hex(
        control["acknowledgement_hex"], f"{label}.acknowledgement_hex"
    )
    return command, acknowledgement


def _validate_route_control_pair(
    control: Mapping[str, Any], label: str
) -> tuple[dict[str, Any], dict[str, Any]]:
    command, acknowledgement = _decoded_control_pair(control, label)
    command = exact_fields(
        command,
        {
            "action",
            "bundle_id",
            "drop_first",
            "format_version",
            "match_limit",
            "phase",
            "revision",
            "seed",
        },
        f"{label}.command",
    )
    acknowledgement = exact_fields(
        acknowledgement,
        {
            "action",
            "bundle_id",
            "command_sha256",
            "dropped",
            "format_version",
            "held",
            "matched",
            "passed",
            "phase",
            "predecessor_command_sha256",
            "released",
            "request_digests",
            "revision",
            "seed",
        },
        f"{label}.acknowledgement",
    )
    if (
        command["format_version"] != 1
        or command["action"] not in {"loss", "hold", "pass"}
        or command["phase"] not in {"restricted_da", "prepare", "commit"}
        or not isinstance(command["bundle_id"], str)
        or SHA256.fullmatch(command["bundle_id"]) is None
        or command["revision"] != acknowledgement["revision"]
        or command["phase"] != acknowledgement["phase"]
        or command["action"] != acknowledgement["action"]
        or command["bundle_id"] != acknowledgement["bundle_id"]
        or command["seed"] != acknowledgement["seed"]
        or acknowledgement["format_version"] != 1
        or acknowledgement["command_sha256"] != control["command_sha256"]
    ):
        raise RunnerError(f"{label} route command acknowledgement is substituted")
    counters = {}
    for field in ("matched", "passed", "dropped", "held", "released"):
        counters[field] = nonnegative_integer(
            acknowledgement[field], f"{label}.acknowledgement.{field}"
        )
    request_digests = acknowledgement["request_digests"]
    if (
        not isinstance(request_digests, list)
        or len(request_digests) != counters["matched"]
        or any(not isinstance(digest, str) or SHA256.fullmatch(digest) is None for digest in request_digests)
        or counters["passed"] + counters["dropped"] + counters["held"]
        != counters["matched"]
        or counters["released"] > counters["held"]
    ):
        raise RunnerError(f"{label} route acknowledgement counters are inconsistent")
    predecessor = acknowledgement["predecessor_command_sha256"]
    if (counters["released"] == 0 and predecessor is not None) or (
        counters["released"] > 0
        and (not isinstance(predecessor, str) or SHA256.fullmatch(predecessor) is None)
    ):
        raise RunnerError(f"{label} route healing predecessor is inconsistent")
    action = command["action"]
    drop_first = nonnegative_integer(command["drop_first"], f"{label}.command.drop_first")
    match_limit = nonnegative_integer(command["match_limit"], f"{label}.command.match_limit")
    if (
        (action == "loss" and not (0 <= drop_first <= match_limit <= 10_000 and match_limit > 0))
        or (action == "hold" and (drop_first, match_limit) != (0, 1))
        or (action == "pass" and (drop_first, match_limit) != (0, 0))
    ):
        raise RunnerError(f"{label} route action bounds are invalid")
    return command, acknowledgement


def validate_fault_trial_control_semantics(
    control_row: Mapping[str, Any],
    *,
    collection: str,
    trial: Mapping[str, Any],
    label: str,
) -> None:
    """Bind each trial declaration to the exact authenticated control semantics."""

    controls = control_row["controls"]
    route_controls: list[tuple[Mapping[str, Any], dict[str, Any], dict[str, Any]]] = []
    for index, control in enumerate(controls):
        if control["control_type"] in {"restricted_da", "prepare", "commit"}:
            command, acknowledgement = _validate_route_control_pair(
                control, f"{label}.controls[{index}]"
            )
            route_controls.append((control, command, acknowledgement))

    if collection == "loss_trials":
        phase = trial["phase"]
        matching = [
            (control, command, ack)
            for control, command, ack in route_controls
            if control["control_type"] == phase and command["phase"] == phase
        ]
        loss = [(command, ack) for _control, command, ack in matching if command["action"] == "loss"]
        healing = [ack for _control, command, ack in matching if command["action"] == "pass"]
        matched = sum(ack["matched"] for _command, ack in loss)
        dropped = sum(ack["dropped"] for _command, ack in loss)
        if (
            len(controls) != 2
            or len(route_controls) != 2
            or len(loss) != 1
            or len(healing) != 1
            or matched == 0
            or dropped * 100 != matched * trial["loss_percent"]
            or any(ack["matched"] == 0 for ack in healing)
            or any(
                control["control_type"] in {"restricted_da", "prepare", "commit"}
                and control["control_type"] != phase
                for control in controls
            )
        ):
            raise RunnerError(f"{label} does not prove its exact route loss and healing")
        return

    if collection == "phase_cut_partitions":
        cut_to_phase = {
            "da_before_availability_qc": "restricted_da",
            "prepare_before_complete_barrier": "prepare",
            "commit_before_complete_barrier": "commit",
        }
        cut = trial["cut"]
        if cut == "restart_before_global_finality":
            validator_restarts = [
                control
                for control in controls
                if control["control_type"] == "validator_restart"
            ]
            global_restarts = [
                control
                for control in controls
                if control["control_type"] == "global_restart"
            ]
            coordinator_restarts = [
                control
                for control in controls
                if control["control_type"] == "coordinator_restart"
            ]
            participants = control_row["participants"]
            participant_restart_coverage = all(
                sum(
                    1
                    for control in validator_restarts
                    if 4 + 4 * dataspace_ordinal
                    <= control["peer_index"]
                    <= 7 + 4 * dataspace_ordinal
                )
                == 1
                for dataspace_ordinal in range(participants)
            )
            restart_controls = [
                *validator_restarts,
                *global_restarts,
                *coordinator_restarts,
            ]
            pid_transitions = {
                (control["before_pid"], control["after_pid"])
                for control in restart_controls
            }
            before_pids = {control["before_pid"] for control in restart_controls}
            after_pids = {control["after_pid"] for control in restart_controls}
            if (
                route_controls
                or len(controls)
                != participants + 2
                or len(validator_restarts) != participants
                or not participant_restart_coverage
                or len(global_restarts) != 1
                or global_restarts[0]["peer_index"] not in range(VALIDATORS_PER_DATASPACE)
                or len(coordinator_restarts) != 1
                or coordinator_restarts[0]["peer_index"] is not None
                or len(pid_transitions) != len(restart_controls)
                or len(before_pids) != len(restart_controls)
                or len(after_pids) != len(restart_controls)
            ):
                raise RunnerError(
                    f"{label} does not prove the exact participant/global/coordinator restart topology"
                )
            return
        phase = cut_to_phase.get(cut)
        holds = [
            (control, command, ack)
            for control, command, ack in route_controls
            if control["control_type"] == phase
            and command["phase"] == phase
            and command["action"] == "hold"
        ]
        passes = [
            (control, command, ack)
            for control, command, ack in route_controls
            if control["control_type"] == phase
            and command["phase"] == phase
            and command["action"] == "pass"
        ]
        hold_digests = {control["command_sha256"] for control, _command, ack in holds if ack["held"] > 0}
        released = sum(ack["released"] for _control, _command, ack in passes)
        if (
            phase is None
            or len(controls) != 2
            or len(route_controls) != 2
            or len(holds) != 1
            or len(passes) != 1
            or len(hold_digests) != 1
            or released == 0
            or any(ack["predecessor_command_sha256"] not in hold_digests for _control, _command, ack in passes)
        ):
            raise RunnerError(f"{label} does not prove an acknowledged Hold-to-Pass phase cut")
        return

    raise RunnerError(f"{label} is outside the loss, phase-cut and restart fault matrix")


def _validate_fault_state_response(
    item: Any,
    *,
    label: str,
    expected_peer_index: int,
) -> tuple[str, str, str, tuple[tuple[str, int], ...]]:
    observation = exact_fields(
        item,
        {
            "peer_index",
            "response_sha256",
            "response_hex",
            "height",
            "commitment",
            "ledger_commitment",
            "replicated_staged_lock_commitment",
            "staged_lock_commitment",
            "counts",
        },
        label,
    )
    if type(observation["peer_index"]) is not int or observation["peer_index"] != expected_peer_index:
        raise RunnerError(f"{label}.peer_index is not canonical")
    raw, decoded = _decode_bound_evidence_json_hex(observation["response_hex"], f"{label}.response_hex")
    if observation["response_sha256"] != hashlib.sha256(raw).hexdigest():
        raise RunnerError(f"{label}.response_sha256 does not bind response_hex")
    decoded = exact_fields(
        decoded,
        {
            "format_version",
            "height",
            "commitment",
            "ledger_commitment",
            "replicated_staged_lock_commitment",
            "staged_lock_commitment",
            "counts",
        },
        f"{label}.decoded_response",
    )
    if type(decoded["format_version"]) is not int or decoded["format_version"] != 1:
        raise RunnerError(f"{label} has an unsupported state-evidence version")
    for field in (
        "commitment",
        "ledger_commitment",
        "replicated_staged_lock_commitment",
        "staged_lock_commitment",
    ):
        digest = observation[field]
        canonical_iroha_hash_body(digest, f"{label}.{field}")
        if decoded[field] != digest:
            raise RunnerError(f"{label}.{field} is invalid or substituted")
    if (
        isinstance(observation["height"], bool)
        or not isinstance(observation["height"], int)
        or observation["height"] <= 0
        or type(decoded["height"]) is not int
        or decoded["height"] != observation["height"]
    ):
        raise RunnerError(f"{label}.height is invalid or substituted")
    counts = exact_fields(observation["counts"], FAULT_STATE_COUNT_FIELDS, f"{label}.counts")
    decoded_counts = exact_fields(
        decoded["counts"], FAULT_STATE_COUNT_FIELDS, f"{label}.decoded_response.counts"
    )
    normalized_counts = tuple(
        (field, nonnegative_integer(counts[field], f"{label}.counts.{field}"))
        for field in sorted(FAULT_STATE_COUNT_FIELDS)
    )
    normalized_by_name = dict(normalized_counts)
    staged_pool_heads = normalized_by_name["staged_pool_heads"]
    staged_nullifiers = normalized_by_name["staged_nullifiers"]
    staged_outputs = normalized_by_name["staged_output_commitments"]
    staged_total = normalized_by_name["staged_locks"]
    if (
        staged_nullifiers != staged_pool_heads * 2
        or staged_outputs != staged_pool_heads * 3
        or staged_total != staged_pool_heads + staged_nullifiers + staged_outputs
    ):
        raise RunnerError(f"{label}.counts has an impossible local staged-lock shape")
    replicated_total = normalized_by_name["replicated_staged_locks"]
    if replicated_total != 0 and (
        replicated_total <= 1
        or (replicated_total - 1) % 9 != 0
        or not 2 <= (replicated_total - 1) // 9 <= 255
    ):
        raise RunnerError(f"{label}.counts has an impossible replicated staged-lock shape")
    # JSON booleans and integral floats compare equal to integers in Python.
    if decoded_counts != counts or any(type(count) is not int for count in decoded_counts.values()):
        raise RunnerError(f"{label}.counts do not bind response_hex")
    return (
        observation["ledger_commitment"],
        observation["replicated_staged_lock_commitment"],
        observation["staged_lock_commitment"],
        normalized_counts,
    )


def _validate_finalized_local_reconciliation(identity, after, previous_local):
    """Keep financial finality exact while local sidecar reservations retire.

    Torii reconciles these reservations asynchronously. They may only decrease
    after financial finality; equal-size reservations must retain their exact
    commitment. Callers must still bind the terminal observation to ``after``.
    """
    counts = dict(identity[3])
    if (_fault_ledger_attempt_identity(identity) != _fault_ledger_attempt_identity(after)
            or identity[1] != after[1]
            or counts["replicated_staged_locks"] != 0):
        raise RunnerError("financial finality or replicated lock release is not atomic")
    local = (counts["staged_locks"], identity[2])
    if local[0] == 0 and local[1] != after[2]:
        raise RunnerError("empty local staging commitment differs from terminal state")
    if previous_local is not None and (
            local[0] > previous_local[0]
            or (local[0] == previous_local[0] and local[1] != previous_local[1])):
        raise RunnerError("local staging increased or changed after financial finality")
    return local


def _fault_observation_phase_contract(
    control_row: Mapping[str, Any],
    *,
    collection: str,
    label: str,
) -> list[tuple[str, frozenset[int], bool, tuple[str, ...]]]:
    """Derive the exact observation contract from canonical authenticated controls."""

    controls = control_row["controls"]
    empty = frozenset()

    def command_binding(control: Mapping[str, Any]) -> str:
        return f"command:{control['command_sha256']}"

    def acknowledgement_binding(control: Mapping[str, Any]) -> str:
        return f"acknowledgement:{control['acknowledgement_sha256']}"

    if collection == "loss_trials":
        loss_count = len(fault_report.REQUIRED_LOSS_PERCENTAGES)
        trial_index = control_row["trial_index"]
        if not 0 <= trial_index < len(fault_report.REQUIRED_LOSS_PHASES) * loss_count:
            raise RunnerError(f"{label} has a non-canonical route-loss trial identity")
        phase = fault_report.REQUIRED_LOSS_PHASES[trial_index // loss_count]
        expected_percentage = fault_report.REQUIRED_LOSS_PERCENTAGES[
            trial_index % loss_count
        ]
        if len(controls) != 2:
            raise RunnerError(f"{label} has a non-canonical route-loss control set")
        parsed = [
            _validate_route_control_pair(control, f"{label}.controls[{index}]")
            for index, control in enumerate(controls)
        ]
        loss_command, loss_ack = parsed[0]
        pass_command, pass_ack = parsed[1]
        if (
            any(control["control_type"] != phase for control in controls)
            or [loss_command["action"], pass_command["action"]] != ["loss", "pass"]
            or any(command["phase"] != phase for command, _ack in parsed)
            or any(command["seed"] != control_row["seed"] for command, _ack in parsed)
            or loss_ack["matched"] == 0
            or loss_ack["dropped"] * 100
            != loss_ack["matched"] * expected_percentage
            or pass_ack["matched"] == 0
            or pass_ack["passed"] != pass_ack["matched"]
            or controls[0]["peer_index"] != VALIDATORS_PER_DATASPACE
            or controls[1]["peer_index"] != controls[0]["peer_index"]
            or loss_command["revision"] >= pass_command["revision"]
        ):
            raise RunnerError(f"{label} has a non-canonical route-loss control set")
        return [
            ("preflight", empty, False, ()),
            (
                f"{phase}_loss",
                empty,
                False,
                (acknowledgement_binding(controls[0]),),
            ),
            (
                "post_recovery",
                empty,
                True,
                (acknowledgement_binding(controls[1]),),
            ),
            ("terminal", empty, True, ()),
        ]

    trial_index = control_row["trial_index"]
    if collection == "phase_cut_partitions" and trial_index in range(3):
        phase = fault_report.REQUIRED_LOSS_PHASES[trial_index]
        if len(controls) != 2:
            raise RunnerError(f"{label} has a non-canonical route-Hold control set")
        parsed = [
            _validate_route_control_pair(control, f"{label}.controls[{index}]")
            for index, control in enumerate(controls)
        ]
        hold_command, hold_ack = parsed[0]
        pass_command, pass_ack = parsed[1]
        if (
            any(control["control_type"] != phase for control in controls)
            or [hold_command["action"], pass_command["action"]] != ["hold", "pass"]
            or any(command["phase"] != phase for command, _ack in parsed)
            or any(command["seed"] != control_row["seed"] for command, _ack in parsed)
            or hold_ack["held"] == 0
            or pass_ack["released"] == 0
            or pass_ack["predecessor_command_sha256"]
            != controls[0]["command_sha256"]
            or controls[0]["peer_index"] != VALIDATORS_PER_DATASPACE
            or controls[1]["peer_index"] != controls[0]["peer_index"]
            or hold_command["revision"] >= pass_command["revision"]
        ):
            raise RunnerError(f"{label} has a non-canonical route-Hold control set")
        return [
            ("preflight", empty, False, ()),
            (
                f"{phase}_hold",
                empty,
                False,
                (acknowledgement_binding(controls[0]),),
            ),
            (
                "post_recovery",
                empty,
                True,
                (acknowledgement_binding(controls[1]),),
            ),
            ("terminal", empty, True, ()),
        ]

    if collection == "phase_cut_partitions" and trial_index == 3:
        participants = control_row["participants"]
        expected_types = ["validator_restart"] * participants + ["global_restart", "coordinator_restart"]
        if (
            len(controls) != len(expected_types)
            or [control["control_type"] for control in controls] != expected_types
        ):
            raise RunnerError(f"{label} has a non-canonical carrier control allowlist")
        committee_controls = controls[:participants]
        committee_targets = tuple(
            (dataspace_ordinal + 1) * VALIDATORS_PER_DATASPACE
            for dataspace_ordinal in range(participants)
        )
        for control_index, (control, expected_peer) in enumerate(
            zip(committee_controls, committee_targets, strict=True)
        ):
            command, _ack = _decoded_control_pair(
                control, f"{label}.controls[{control_index}]"
            )
            if (
                control["peer_index"] != expected_peer
                or command.get("operation") != "stop_validator_for_quorum_progress"
            ):
                raise RunnerError(
                    f"{label} has a non-canonical committee-restart control"
                )
        global_control = controls[participants]
        global_command, _global_ack = _decoded_control_pair(
            global_control, f"{label}.controls[{participants}]"
        )
        if (
            global_control["peer_index"] != 0
            or global_command.get("operation") != "restart_validator"
            or controls[participants + 1]["peer_index"] is not None
        ):
            raise RunnerError(f"{label} has a non-canonical global recovery topology")
        return [
            ("preflight", empty, False, ()),
            (
                "committee_unavailable",
                frozenset(committee_targets),
                False,
                tuple(command_binding(control) for control in committee_controls),
            ),
            (
                "committee_recovery",
                empty,
                False,
                tuple(
                    acknowledgement_binding(control)
                    for control in committee_controls
                ),
            ),
            (
                "global_restart",
                frozenset({0}),
                False,
                (command_binding(global_control),),
            ),
            (
                "global_recovery",
                empty,
                False,
                (acknowledgement_binding(global_control),),
            ),
            ("post_recovery", empty, True, ()),
            ("terminal", empty, True, ()),
        ]

    raise RunnerError(f"{label} has an unsupported fault scenario")


def _fault_attempt_response(
    evidence: Any,
    *,
    label: str,
    peer_index: int,
) -> tuple[str, tuple[str, str, str, tuple[tuple[str, int], ...]]]:
    """Decode one canonical public state response carried by an attempt run."""

    raw, decoded = _decode_bound_evidence_json_hex(evidence, label)
    response_sha256 = hashlib.sha256(raw).hexdigest()
    observation = {
        "peer_index": peer_index,
        "response_sha256": response_sha256,
        "response_hex": evidence,
        "height": decoded.get("height"),
        "commitment": decoded.get("commitment"),
        "ledger_commitment": decoded.get("ledger_commitment"),
        "replicated_staged_lock_commitment": decoded.get(
            "replicated_staged_lock_commitment"
        ),
        "staged_lock_commitment": decoded.get("staged_lock_commitment"),
        "counts": decoded.get("counts"),
    }
    return response_sha256, _validate_fault_state_response(
        observation,
        label=label,
        expected_peer_index=peer_index,
    )


def _fault_ledger_attempt_identity(
    identity: tuple[str, str, str, tuple[tuple[str, int], ...]],
) -> tuple[str, tuple[tuple[str, int], ...]]:
    """Project a state identity onto financial APS state, excluding staged locks."""

    ledger, _replicated_staged, _staged, counts = identity
    return (
        ledger,
        tuple((field, count) for field, count in counts if field in FAULT_LEDGER_COUNT_FIELDS),
    )


def validate_fault_observation_records(
    records: Sequence[Mapping[str, Any]],
    *,
    participants: int,
    seed: int,
    run: int,
    control_by_record: Mapping[str, Mapping[str, Any]],
) -> tuple[dict[str, Mapping[str, Any]], int]:
    """Validate snapshots plus control-bound continuous coverage for every peer."""

    by_record: dict[str, Mapping[str, Any]] = {}
    observed_bundle_ids: set[str] = set()
    total_continuous_checks = 0
    peer_count = (participants + 1) * VALIDATORS_PER_DATASPACE
    for index, item in enumerate(records):
        row = exact_fields(
            item,
            {
                "record",
                "bundle_id",
                "participants",
                "seed",
                "run",
                "collection",
                "trial_index",
                "expected_after_state",
                "continuous_checks",
                "continuous_observations",
                "partial_visibility_observed",
                "partial_spendable_observations",
                "snapshots",
            },
            f"fault observation evidence[{index}]",
        )
        record_id = row["record"]
        if (
            not isinstance(record_id, str)
            or re.fullmatch(r"[a-z0-9][a-z0-9._:-]{0,127}", record_id) is None
            or record_id in by_record
        ):
            raise RunnerError(f"fault observation evidence[{index}].record is invalid or reused")
        bundle_id = row["bundle_id"]
        if (
            not isinstance(bundle_id, str)
            or SHA256.fullmatch(bundle_id) is None
            or bundle_id == "0" * 64
        ):
            raise RunnerError(f"fault observation evidence[{index}].bundle_id is invalid")
        if bundle_id in observed_bundle_ids:
            raise RunnerError("fault observation evidence reuses an APS bundle")
        observed_bundle_ids.add(bundle_id)
        if (
            row["participants"] != participants
            or row["seed"] != seed
            or row["run"] != run
            or row["collection"]
            not in {"loss_trials", "phase_cut_partitions"}
            or isinstance(row["trial_index"], bool)
            or not isinstance(row["trial_index"], int)
            or row["trial_index"] < 0
        ):
            raise RunnerError(f"fault observation evidence[{index}] changes its bound job")
        control_row = control_by_record.get(record_id)
        if (
            control_row is None
            or control_row["bundle_id"] != bundle_id
            or control_row["participants"] != participants
            or control_row["seed"] != seed
            or control_row["run"] != run
            or control_row["collection"] != row["collection"]
            or control_row["trial_index"] != row["trial_index"]
        ):
            raise RunnerError(
                f"fault observation evidence[{index}] has no exact authenticated control record"
            )
        expected_after_state = row["expected_after_state"]
        if expected_after_state not in {"reverted", "finalized"}:
            raise RunnerError(
                f"fault observation evidence[{index}].expected_after_state is invalid"
            )
        if expected_after_state != "finalized":
            raise RunnerError(f"fault observation evidence[{index}] must recover finalization")
        requires_full_prepare_locks = True
        checks = positive_integer(
            row["continuous_checks"], f"fault observation evidence[{index}].continuous_checks"
        )
        if checks < peer_count:
            raise RunnerError(
                f"fault observation evidence[{index}] did not continuously sample every validator"
            )
        total_continuous_checks += checks
        if row["partial_visibility_observed"] is not False:
            raise RunnerError(f"fault observation evidence[{index}] observed partial visibility")
        if row["partial_spendable_observations"] != 0:
            raise RunnerError(f"fault observation evidence[{index}] observed partial spendability")
        snapshots = row["snapshots"]
        if not isinstance(snapshots, list) or [snapshot.get("label") if isinstance(snapshot, dict) else None for snapshot in snapshots] != [
            "before",
            "nonfinalized",
            "after",
        ]:
            raise RunnerError(
                f"fault observation evidence[{index}] requires before/nonfinalized/after snapshots"
            )
        state_vectors: dict[str, list[tuple[str, str, tuple[tuple[str, int], ...]]]] = {}
        for snapshot_index, snapshot_item in enumerate(snapshots):
            snapshot = exact_fields(
                snapshot_item,
                {"label", "validators"},
                f"fault observation evidence[{index}].snapshots[{snapshot_index}]",
            )
            validators = snapshot["validators"]
            if not isinstance(validators, list) or len(validators) != peer_count:
                raise RunnerError(
                    f"fault observation evidence[{index}].snapshots[{snapshot_index}] must cover every validator"
                )
            state_vectors[snapshot["label"]] = [
                _validate_fault_state_response(
                    validator,
                    label=(
                        f"fault observation evidence[{index}].snapshots[{snapshot_index}]"
                        f".validators[{peer_index}]"
                    ),
                    expected_peer_index=peer_index,
                )
                for peer_index, validator in enumerate(validators)
            ]
        before = state_vectors["before"]
        nonfinalized = state_vectors["nonfinalized"]
        after = state_vectors["after"]
        if len(set(before)) != 1:
            raise RunnerError(
                f"fault observation evidence[{index}] lacks a coherent before state"
            )
        before_ledger = {
            (
                ledger,
                tuple((field, count) for field, count in counts if field in FAULT_LEDGER_COUNT_FIELDS),
            )
            for ledger, _replicated_staged, _staged, counts in before
        }
        nonfinalized_ledger = {
            (
                ledger,
                tuple((field, count) for field, count in counts if field in FAULT_LEDGER_COUNT_FIELDS),
            )
            for ledger, _replicated_staged, _staged, counts in nonfinalized
        }
        if len(before_ledger) != 1 or nonfinalized_ledger != before_ledger:
            raise RunnerError(
                f"fault observation evidence[{index}] changed a financial APS map before finality"
            )
        if requires_full_prepare_locks:
            before_counts = dict(before[0][3])
            lock_fields = {
                "staged_pool_heads",
                "staged_nullifiers",
                "staged_output_commitments",
                "replicated_staged_locks",
                "staged_locks",
            }
            if any(before_counts[field] != 0 for field in lock_fields):
                raise RunnerError(
                    f"fault observation evidence[{index}] Prepare-lock baseline is not empty"
                )
            expected_replicated_count = 1 + participants * 9
            replicated_states = {
                (replicated_staged, dict(counts)["replicated_staged_locks"])
                for _ledger, replicated_staged, _staged, counts in nonfinalized
            }
            if replicated_states != {
                (nonfinalized[0][1], expected_replicated_count)
            } or nonfinalized[0][1] == before[0][1]:
                raise RunnerError(
                    f"fault observation evidence[{index}] lacks one coherent full replicated Prepare lock"
                )
            committee_commitments: dict[int, str] = {}
            for peer_index, (_ledger, _replicated, local_commitment, counts_tuple) in enumerate(
                nonfinalized
            ):
                counts = dict(counts_tuple)
                if peer_index < VALIDATORS_PER_DATASPACE:
                    if (
                        any(
                            counts[field] != 0
                            for field in {
                                "staged_pool_heads",
                                "staged_nullifiers",
                                "staged_output_commitments",
                                "staged_locks",
                            }
                        )
                        or local_commitment != before[0][2]
                    ):
                        raise RunnerError(
                            f"fault observation evidence[{index}] gives a global validator a local lock"
                        )
                    continue
                if (
                    counts["staged_pool_heads"] != 1
                    or counts["staged_nullifiers"] != 2
                    or counts["staged_output_commitments"] != 3
                    or counts["staged_locks"] != 6
                    or local_commitment == before[0][2]
                ):
                    raise RunnerError(
                        f"fault observation evidence[{index}] lacks one complete local leg lock"
                    )
                committee = (
                    peer_index - VALIDATORS_PER_DATASPACE
                ) // VALIDATORS_PER_DATASPACE
                existing = committee_commitments.setdefault(
                    committee, local_commitment
                )
                if existing != local_commitment:
                    raise RunnerError(
                        f"fault observation evidence[{index}] has divergent committee-local locks"
                    )
            if len(committee_commitments) != participants:
                raise RunnerError(
                    f"fault observation evidence[{index}] omits a committee-local lock"
                )
        if len(set(after)) != 1:
            raise RunnerError(
                f"fault observation evidence[{index}] did not converge every validator"
            )
        before_identity = before[0]
        after_identity = after[0]
        if expected_after_state == "reverted":
            if after_identity != before_identity:
                raise RunnerError(
                    f"fault observation evidence[{index}] did not restore pre-carrier state"
                )
        else:
            (
                before_ledger_commitment,
                before_replicated_staged,
                before_staged,
                before_counts_tuple,
            ) = before_identity
            (
                after_ledger_commitment,
                after_replicated_staged,
                after_staged,
                after_counts_tuple,
            ) = after_identity
            before_counts = dict(before_counts_tuple)
            after_counts = dict(after_counts_tuple)
            unchanged = {
                "governance",
                "pools",
                "abort_markers",
                "staged_pool_heads",
                "staged_nullifiers",
                "staged_output_commitments",
                "replicated_staged_locks",
                "staged_locks",
            }
            expected_deltas = {
                "roots": participants,
                "nullifiers": participants * 2,
                "commitments": participants * 3,
                "encrypted_outputs": participants * 3,
                "replay_markers": 1,
                "receipts": 1,
            }
            if (
                after_ledger_commitment == before_ledger_commitment
                or after_replicated_staged != before_replicated_staged
                or after_staged != before_staged
                or after_counts["replicated_staged_locks"] != 0
                or after_counts["staged_locks"] != 0
                or any(after_counts[field] != before_counts[field] for field in unchanged)
                or any(
                    after_counts[field] != before_counts[field] + delta
                    for field, delta in expected_deltas.items()
                )
            ):
                raise RunnerError(
                    f"fault observation evidence[{index}] is not one complete {participants}-leg finalization"
                )
        phase_contract = _fault_observation_phase_contract(
            control_row,
            collection=row["collection"],
            label=f"fault observation evidence[{index}]",
        )
        continuous_observations = row["continuous_observations"]
        if not isinstance(continuous_observations, list) or len(continuous_observations) != peer_count:
            raise RunnerError(
                f"fault observation evidence[{index}].continuous_observations must cover every validator"
            )
        captured_checks = 0
        for peer_index, summary_item in enumerate(continuous_observations):
            summary = exact_fields(
                summary_item,
                {
                    "peer_index",
                    "check_count",
                    "poll_failure_count",
                    "first_response_sha256",
                    "last_response_sha256",
                    "response_chain_sha256",
                    "baseline_observations",
                    "finalized_observations",
                    "phase_coverage",
                },
                f"fault observation evidence[{index}].continuous_observations[{peer_index}]",
            )
            if summary["peer_index"] != peer_index:
                raise RunnerError(
                    f"fault observation evidence[{index}].continuous_observations is reordered"
                )
            check_count = positive_integer(
                summary["check_count"],
                f"fault observation evidence[{index}].continuous_observations[{peer_index}].check_count",
            )
            if check_count < 3:
                raise RunnerError(
                    f"fault observation evidence[{index}].continuous_observations[{peer_index}] lacks a live polling observation"
                )
            poll_failure_count = nonnegative_integer(
                summary["poll_failure_count"],
                f"fault observation evidence[{index}].continuous_observations[{peer_index}].poll_failure_count",
            )
            baseline_observations = nonnegative_integer(
                summary["baseline_observations"],
                f"fault observation evidence[{index}].continuous_observations[{peer_index}].baseline_observations",
            )
            finalized_observations = nonnegative_integer(
                summary["finalized_observations"],
                f"fault observation evidence[{index}].continuous_observations[{peer_index}].finalized_observations",
            )
            if baseline_observations + finalized_observations != check_count:
                raise RunnerError(
                    f"fault observation evidence[{index}].continuous_observations[{peer_index}] has an unclassified observation"
                )
            if baseline_observations == 0 or (
                expected_after_state == "reverted" and finalized_observations != 0
            ) or (
                expected_after_state == "finalized" and finalized_observations == 0
            ):
                raise RunnerError(
                    f"fault observation evidence[{index}].continuous_observations[{peer_index}] contradicts the trial outcome"
                )
            response_chain = hashlib.sha256()
            response_chain.update(FAULT_CONTINUOUS_OBSERVATION_DOMAIN_V1)
            response_chain.update(bytes.fromhex(bundle_id))
            response_chain.update(struct.pack("<Q", peer_index))
            recomputed_first_response: str | None = None
            recomputed_last_response: str | None = None
            seen_finalized = False
            previous_final_local = None
            phase_coverage = summary["phase_coverage"]
            if (
                not isinstance(phase_coverage, list)
                or len(phase_coverage) != len(phase_contract)
            ):
                raise RunnerError(
                    f"fault observation evidence[{index}].continuous_observations[{peer_index}] has incomplete phase coverage"
                )
            captured_phase_successes = 0
            captured_phase_failures = 0
            captured_phase_baseline = 0
            captured_phase_finalized = 0
            for phase_index, (phase_item, contract) in enumerate(
                zip(phase_coverage, phase_contract, strict=True)
            ):
                phase = exact_fields(
                    phase_item,
                    {
                        "phase",
                        "expected_unavailable",
                        "finalization_allowed",
                        "successful_observations",
                        "poll_failures",
                        "baseline_observations",
                        "finalized_observations",
                        "checkpoint_attempt",
                        "checkpoint_control_bindings",
                        "attempt_chain_sha256",
                        "attempts",
                    },
                    (
                        f"fault observation evidence[{index}].continuous_observations"
                        f"[{peer_index}].phase_coverage[{phase_index}]"
                    ),
                )
                (
                    expected_phase,
                    expected_unavailable_peers,
                    finalization_allowed,
                    expected_checkpoint_bindings,
                ) = contract
                expected_unavailable = peer_index in expected_unavailable_peers
                if (
                    phase["phase"] != expected_phase
                    or phase["expected_unavailable"] is not expected_unavailable
                    or phase["finalization_allowed"] is not finalization_allowed
                    or phase["checkpoint_control_bindings"]
                    != list(expected_checkpoint_bindings)
                ):
                    raise RunnerError(
                        f"fault observation evidence[{index}].continuous_observations[{peer_index}] phase coverage contradicts authenticated controls"
                    )
                phase_successes = nonnegative_integer(
                    phase["successful_observations"],
                    (
                        f"fault observation evidence[{index}].continuous_observations"
                        f"[{peer_index}].phase_coverage[{phase_index}].successful_observations"
                    ),
                )
                phase_failures = nonnegative_integer(
                    phase["poll_failures"],
                    (
                        f"fault observation evidence[{index}].continuous_observations"
                        f"[{peer_index}].phase_coverage[{phase_index}].poll_failures"
                    ),
                )
                phase_baseline = nonnegative_integer(
                    phase["baseline_observations"],
                    (
                        f"fault observation evidence[{index}].continuous_observations"
                        f"[{peer_index}].phase_coverage[{phase_index}].baseline_observations"
                    ),
                )
                phase_finalized = nonnegative_integer(
                    phase["finalized_observations"],
                    (
                        f"fault observation evidence[{index}].continuous_observations"
                        f"[{peer_index}].phase_coverage[{phase_index}].finalized_observations"
                    ),
                )
                checkpoint_attempt = nonnegative_integer(
                    phase["checkpoint_attempt"],
                    (
                        f"fault observation evidence[{index}].continuous_observations"
                        f"[{peer_index}].phase_coverage[{phase_index}].checkpoint_attempt"
                    ),
                )
                if expected_phase == "preflight" and phase_successes < 2:
                    raise RunnerError(
                        f"fault observation evidence[{index}].continuous_observations[{peer_index}] lacks a live preflight poll"
                    )
                attempts = phase["attempts"]
                if not isinstance(attempts, list) or not attempts:
                    raise RunnerError(
                        f"fault observation evidence[{index}].continuous_observations[{peer_index}] has no ordered phase attempts"
                    )
                attempt_chain = hashlib.sha256()
                attempt_chain.update(FAULT_CONTINUOUS_OBSERVATION_PHASE_DOMAIN_V1)
                attempt_chain.update(bytes.fromhex(bundle_id))
                attempt_chain.update(struct.pack("<Q", peer_index))
                attempt_chain.update(struct.pack("<Q", phase_index))
                phase_name = expected_phase.encode("ascii")
                attempt_chain.update(struct.pack("<Q", len(phase_name)))
                attempt_chain.update(phase_name)
                attempt_chain.update(bytes((int(expected_unavailable),)))
                attempt_chain.update(bytes((int(finalization_allowed),)))
                logical_attempt = 0
                recomputed_phase_successes = 0
                recomputed_phase_failures = 0
                recomputed_phase_baseline = 0
                recomputed_phase_finalized = 0
                post_checkpoint_successes = 0
                post_checkpoint_failures = 0
                previous_run: tuple[str, str] | None = None
                for run_index, attempt_item in enumerate(attempts):
                    attempt = exact_fields(
                        attempt_item,
                        {"class", "evidence", "repetitions"},
                        (
                            f"fault observation evidence[{index}].continuous_observations"
                            f"[{peer_index}].phase_coverage[{phase_index}].attempts[{run_index}]"
                        ),
                    )
                    attempt_class = attempt["class"]
                    evidence = attempt["evidence"]
                    repetitions = positive_integer(
                        attempt["repetitions"],
                        (
                            f"fault observation evidence[{index}].continuous_observations"
                            f"[{peer_index}].phase_coverage[{phase_index}]"
                            f".attempts[{run_index}].repetitions"
                        ),
                    )
                    if (
                        attempt_class
                        not in {"baseline", "finalized", "expected_unavailable"}
                        or not isinstance(evidence, str)
                        or previous_run == (attempt_class, evidence)
                    ):
                        raise RunnerError(
                            f"fault observation evidence[{index}].continuous_observations[{peer_index}] has a non-canonical attempt stream"
                        )
                    previous_run = (attempt_class, evidence)
                    if (
                        logical_attempt + repetitions
                        > FAULT_CONTINUOUS_MAX_ATTEMPTS_PER_PEER
                    ):
                        raise RunnerError(
                            f"fault observation evidence[{index}].continuous_observations[{peer_index}] exceeds the attempt bound"
                        )
                    response_digest: str | None = None
                    response_identity = None
                    if attempt_class == "expected_unavailable":
                        if (
                            not expected_unavailable
                            or evidence
                            != FAULT_CONTINUOUS_EXPECTED_UNAVAILABLE_CLASS_V1
                        ):
                            raise RunnerError(
                                f"fault observation evidence[{index}].continuous_observations[{peer_index}] has an unallowlisted poll failure"
                            )
                    else:
                        response_digest, response_identity = _fault_attempt_response(
                            evidence,
                            label=(
                                f"fault observation evidence[{index}].continuous_observations"
                                f"[{peer_index}].phase_coverage[{phase_index}]"
                                f".attempts[{run_index}].evidence"
                            ),
                            peer_index=peer_index,
                        )
                        if attempt_class == "baseline":
                            if (
                                seen_finalized
                                or _fault_ledger_attempt_identity(response_identity)
                                != _fault_ledger_attempt_identity(before_identity)
                            ):
                                raise RunnerError(
                                    f"fault observation evidence[{index}].continuous_observations[{peer_index}] finalized state rolled back or was misclassified"
                                )
                        else:
                            if not finalization_allowed or expected_after_state != "finalized":
                                raise RunnerError("financial finality in a disallowed phase")
                            previous_final_local = _validate_finalized_local_reconciliation(
                                response_identity, after_identity, previous_final_local)
                            if phase["phase"] == "terminal" and response_identity != after_identity:
                                raise RunnerError("terminal observation retains local staging")
                    for _ in range(repetitions):
                        after_checkpoint = logical_attempt >= checkpoint_attempt
                        if attempt_class == "expected_unavailable":
                            recomputed_phase_failures += 1
                            if after_checkpoint:
                                post_checkpoint_failures += 1
                            attempt_chain.update(b"\x00")
                            attempt_chain.update(
                                FAULT_CONTINUOUS_EXPECTED_UNAVAILABLE_CLASS_V1.encode(
                                    "ascii"
                                )
                            )
                        else:
                            assert response_digest is not None
                            recomputed_phase_successes += 1
                            if after_checkpoint:
                                post_checkpoint_successes += 1
                            if attempt_class == "baseline":
                                recomputed_phase_baseline += 1
                                attempt_chain.update(b"\x01")
                            else:
                                recomputed_phase_finalized += 1
                                seen_finalized = True
                                attempt_chain.update(b"\x02")
                            digest_bytes = bytes.fromhex(response_digest)
                            attempt_chain.update(digest_bytes)
                            response_chain.update(digest_bytes)
                            recomputed_first_response = (
                                recomputed_first_response or response_digest
                            )
                            recomputed_last_response = response_digest
                        logical_attempt += 1
                if not 0 <= checkpoint_attempt < logical_attempt:
                    raise RunnerError(
                        f"fault observation evidence[{index}].continuous_observations[{peer_index}] has no post-checkpoint attempt"
                    )
                attempt_chain.update(b"checkpoint\0")
                attempt_chain.update(struct.pack("<Q", checkpoint_attempt))
                attempt_chain.update(b"checkpoint-controls\0")
                attempt_chain.update(
                    struct.pack("<Q", len(expected_checkpoint_bindings))
                )
                for binding in expected_checkpoint_bindings:
                    encoded_binding = binding.encode("ascii")
                    attempt_chain.update(struct.pack("<Q", len(encoded_binding)))
                    attempt_chain.update(encoded_binding)
                if (
                    recomputed_phase_successes != phase_successes
                    or recomputed_phase_failures != phase_failures
                    or recomputed_phase_baseline != phase_baseline
                    or recomputed_phase_finalized != phase_finalized
                    or phase_baseline + phase_finalized != phase_successes
                    or attempt_chain.hexdigest() != phase["attempt_chain_sha256"]
                ):
                    raise RunnerError(
                        f"fault observation evidence[{index}].continuous_observations[{peer_index}] attempt stream does not bind its phase summary"
                    )
                if expected_unavailable:
                    if post_checkpoint_failures == 0:
                        raise RunnerError(
                            f"fault observation evidence[{index}].continuous_observations[{peer_index}] did not observe its authenticated outage after the fault checkpoint"
                        )
                elif post_checkpoint_successes == 0 or phase_failures != 0:
                    raise RunnerError(
                        f"fault observation evidence[{index}].continuous_observations[{peer_index}] did not successfully cover an available phase after the fault checkpoint"
                    )
                captured_phase_successes += phase_successes
                captured_phase_failures += phase_failures
                captured_phase_baseline += phase_baseline
                captured_phase_finalized += phase_finalized
            if (
                captured_phase_successes != check_count
                or captured_phase_failures != poll_failure_count
                or captured_phase_baseline != baseline_observations
                or captured_phase_finalized != finalized_observations
                or captured_phase_successes + captured_phase_failures
                > FAULT_CONTINUOUS_MAX_ATTEMPTS_PER_PEER
            ):
                raise RunnerError(
                    f"fault observation evidence[{index}].continuous_observations[{peer_index}] phase totals do not equal its summary"
                )
            if (
                recomputed_first_response is None
                or recomputed_last_response is None
                or summary["first_response_sha256"] != recomputed_first_response
                or summary["last_response_sha256"] != recomputed_last_response
                or summary["response_chain_sha256"] != response_chain.hexdigest()
                or recomputed_first_response
                != snapshots[0]["validators"][peer_index]["response_sha256"]
                or recomputed_last_response
                != snapshots[2]["validators"][peer_index]["response_sha256"]
            ):
                raise RunnerError(
                    f"fault observation evidence[{index}].continuous_observations[{peer_index}] chain is invalid or not bound to the exemplar endpoints"
                )
            captured_checks += check_count
        if captured_checks != checks:
            raise RunnerError(
                f"fault observation evidence[{index}].continuous_checks does not equal its per-validator summaries"
            )
        by_record[record_id] = row
    return by_record, total_continuous_checks


def materialize_fault_response(
    response: Mapping[str, Any],
    *,
    plan: Mapping[str, Any],
    job: Mapping[str, Any],
    evidence_dir: Path,
    publication_root: Path,
) -> tuple[dict[str, Any], list[dict[str, Any]]]:
    """Validate a fault response and bind it to transcript/capture JSONL files."""

    common = validate_common_response(response, plan=plan, job=job)
    payload = exact_fields(common["payload"], FAULT_PAYLOAD_FIELDS, "fault payload")
    participants = job["participants"]
    seed = job["seed"]
    run = job["run"]
    if payload["crash_recoveries"] != []:
        raise RunnerError("fault payload cannot claim persistence-cut trials outside the fault matrix")
    collections = ("loss_trials", "phase_cut_partitions")
    trial_fields = {
        "loss_trials": {
            "phase",
            "loss_percent",
            "control_acknowledged",
            "healed",
            "converged",
            "partial_visibility_observed",
            "control_transcript_sha256",
            "control_transcript_record",
            "observation_capture_sha256",
            "observation_capture_record",
        },
        "phase_cut_partitions": {
            "cut",
            "control_acknowledged",
            "delayed_delivery",
            "healed",
            "converged",
            "partial_visibility_observed",
            "control_transcript_sha256",
            "control_transcript_record",
            "observation_capture_sha256",
            "observation_capture_record",
        },
    }
    try:
        evidence_entries = list(evidence_dir.iterdir())
    except OSError as error:
        raise RunnerError(f"cannot enumerate fault evidence: {error}") from error
    expected_evidence_names = {
        FAULT_CONTROL_EVIDENCE_FILE,
        FAULT_OBSERVATION_EVIDENCE_FILE,
    }
    if (
        {entry.name for entry in evidence_entries} != expected_evidence_names
        or any(entry.is_symlink() or not entry.is_file() for entry in evidence_entries)
    ):
        raise RunnerError(
            "fault harness must emit exactly the bound control and observation JSONL files"
        )
    control_source = regular_file_under(
        evidence_dir,
        PurePosixPath(FAULT_CONTROL_EVIDENCE_FILE),
        "fault control evidence",
    )
    observation_source = regular_file_under(
        evidence_dir,
        PurePosixPath(FAULT_OBSERVATION_EVIDENCE_FILE),
        "fault observation evidence",
    )
    control_rows, control_binding = read_bound_jsonl_file(
        control_source, "fault control evidence"
    )
    observation_rows, observation_binding = read_bound_jsonl_file(
        observation_source, "fault observation evidence"
    )
    control_by_record = validate_fault_control_records(
        control_rows, participants=participants, seed=seed, run=run
    )
    observation_by_record, total_continuous_checks = validate_fault_observation_records(
        observation_rows,
        participants=participants,
        seed=seed,
        run=run,
        control_by_record=control_by_record,
    )
    prepared: dict[str, list[dict[str, Any]]] = {}
    atomicity = payload["atomicity"]
    if not isinstance(atomicity, dict):
        raise RunnerError("fault payload.atomicity must be an object")
    validate_prepare_qc_normalization(
        payload["prepare_qc_normalization"],
        "fault payload.prepare_qc_normalization",
    )
    observed_bundle_ids: set[str] = set()
    for collection in collections:
        trials = payload[collection]
        if not isinstance(trials, list):
            raise RunnerError(f"fault payload.{collection} must be a list")
        prepared[collection] = []
        for index, item in enumerate(trials):
            trial = exact_fields(
                item, trial_fields[collection], f"fault payload.{collection}[{index}]"
            )
            record_id = f"n{participants}:s{seed}:r{run}:{collection}:{index}"
            if (
                trial["control_transcript_sha256"] != control_binding["sha256"]
                or trial["control_transcript_record"] != record_id
                or trial["observation_capture_sha256"]
                != observation_binding["sha256"]
                or trial["observation_capture_record"] != record_id
            ):
                raise RunnerError(
                    f"fault payload.{collection}[{index}] does not bind the exact harness evidence"
                )
            control_row = control_by_record.get(record_id)
            observation_row = observation_by_record.get(record_id)
            if (
                control_row is None
                or observation_row is None
                or control_row["collection"] != collection
                or observation_row["collection"] != collection
                or control_row["trial_index"] != index
                or observation_row["trial_index"] != index
                or control_row["bundle_id"] != observation_row["bundle_id"]
                or control_row["bundle_id"] in observed_bundle_ids
            ):
                raise RunnerError(
                    f"fault payload.{collection}[{index}] has no unique exact bundle-bound evidence record"
                )
            observed_bundle_ids.add(control_row["bundle_id"])
            validate_fault_trial_control_semantics(
                control_row,
                collection=collection,
                trial=trial,
                label=f"fault payload.{collection}[{index}]",
            )
            if (
                observation_row["partial_visibility_observed"]
                != trial["partial_visibility_observed"]
                or observation_row["partial_spendable_observations"]
                != atomicity.get("partial_spendable_observations")
            ):
                raise RunnerError(
                    f"fault payload.{collection}[{index}] contradicts its state observations"
                )
            prepared[collection].append(dict(trial))
    expected_record_count = sum(len(prepared[collection]) for collection in collections)
    if (
        len(control_by_record) != expected_record_count
        or len(observation_by_record) != expected_record_count
    ):
        raise RunnerError("fault evidence contains missing or undeclared trial records")
    if atomicity.get("continuous_checks") != total_continuous_checks:
        raise RunnerError(
            "fault payload.atomicity.continuous_checks does not equal the captured observations"
        )
    stem = f"n{participants}-s{seed}-r{run}"
    control_path = publication_root / "fault" / "control" / f"{stem}.jsonl"
    capture_path = publication_root / "fault" / "observations" / f"{stem}.jsonl"
    copy_bound_file(control_source, control_path, expected=control_binding)
    copy_bound_file(observation_source, capture_path, expected=observation_binding)
    raw = {
        "version": VERSION,
        "protocol": PROTOCOL,
        "commit": plan["commit"],
        "hardware_sha256": plan["hardware"]["sha256"],
        "configuration_sha256": job["configuration_sha256"],
        "participants": participants,
        "seed": seed,
        "run": run,
        "validators_per_dataspace": VALIDATORS_PER_DATASPACE,
        "quorum": QUORUM,
        "mandatory_signed_rs16_da_rbc": True,
        "authenticated_private_settlement_route_control": True,
        "committee_validator_restarts": payload[
            "committee_validator_restarts"
        ],
        "maximum_simultaneously_unavailable_per_committee": payload[
            "maximum_simultaneously_unavailable_per_committee"
        ],
        "quorum_progress_with_one_unavailable": payload[
            "quorum_progress_with_one_unavailable"
        ],
        "coordinator_restarted": payload["coordinator_restarted"],
        "global_node_restarted": payload["global_node_restarted"],
        "loss_trials": prepared["loss_trials"],
        "phase_cut_partitions": prepared["phase_cut_partitions"],
        "crash_recoveries": [],
        "atomicity": payload["atomicity"],
        "all_nodes_converged": payload["all_nodes_converged"],
    }
    try:
        fault_report.parse_run(raw, f"harness:{job['request_id']}")
    except fault_report.FaultEvidenceError as error:
        raise RunnerError(f"fault harness result is incomplete: {error}") from error
    artifacts = [
        {
            "kind": "operator_log",
            **file_binding(control_path, relative_to=publication_root),
        },
        {
            "kind": "sanitized_capture",
            **file_binding(capture_path, relative_to=publication_root),
        },
    ]
    return raw, artifacts




def _read_exact_stream(stream: Any, length: int, label: str) -> bytes:
    raw = stream.read(length)
    if len(raw) != length:
        raise RunnerError(f"{label} is truncated")
    return raw


def _derive_leakage_block_count(path: Path) -> int:
    """Replay the bounded release-only block-wire framing without decoding blocks."""

    descriptor, metadata = _open_regular_nofollow(path)
    try:
        with os.fdopen(descriptor, "rb") as stream:
            if _read_exact_stream(stream, len(LEAKAGE_BLOCK_WIRE_MAGIC_V1), "block wire") != LEAKAGE_BLOCK_WIRE_MAGIC_V1:
                raise RunnerError("leakage block-wire capture has the wrong framing domain")
            count = struct.unpack("<I", _read_exact_stream(stream, 4, "block count"))[0]
            if count != 1:
                raise RunnerError("leakage block-wire capture must contain exactly one carrier")
            consumed = len(LEAKAGE_BLOCK_WIRE_MAGIC_V1) + 4
            for index in range(count):
                length = struct.unpack(
                    "<Q", _read_exact_stream(stream, 8, f"block[{index}] length")
                )[0]
                if length == 0 or length > leakage_audit.DEFAULT_MAX_FILE_BYTES:
                    raise RunnerError("leakage block-wire payload length is outside its bound")
                consumed += 8
                remaining = length
                while remaining:
                    chunk = stream.read(min(remaining, 1024 * 1024))
                    if not chunk:
                        raise RunnerError(f"leakage block[{index}] is truncated")
                    remaining -= len(chunk)
                    consumed += len(chunk)
            if stream.read(1):
                raise RunnerError("leakage block-wire capture has trailing bytes")
            final_metadata = os.fstat(stream.fileno())
    finally:
        if descriptor >= 0:
            try:
                os.close(descriptor)
            except OSError:
                pass
    stable = ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")
    if consumed != metadata.st_size or any(
        getattr(metadata, field) != getattr(final_metadata, field) for field in stable
    ):
        raise RunnerError("leakage block-wire capture changed during replay")
    return count


def _leakage_storage_component_group(component: str) -> str | None:
    """Archive group of one declared storage component, or None if undeclared."""

    for candidate, _root, _pattern, group, _class, _requirement in LEAKAGE_STORAGE_COMPONENTS:
        if candidate == component:
            return group
    return None


def _leakage_storage_kind_group(kind: str) -> str:
    for group, candidate in LEAKAGE_STORAGE_GROUP_KINDS.items():
        if candidate == kind:
            return group
    raise RunnerError(f"unknown leakage storage frame kind {kind}")


def _leakage_storage_archive_component(relative_path: str, surface: str) -> str:
    """Component id of one archived storage file at `<component>/peer-<idx>/<ordinal>`."""

    match = LEAKAGE_STORAGE_ARCHIVE_PATH.fullmatch(relative_path)
    if match is None or _leakage_storage_component_group(match.group(1)) != surface:
        raise RunnerError(
            f"restricted {surface} source path is not a declared storage component path"
        )
    return match.group(1)


U64_MAX = (1 << 64) - 1


class _LeakageStoragePattern:
    """One declared storage path pattern whose tokens hold only their writers' values."""

    _TOKENS = {
        "{hex64}": "[0-9a-f]{64}",
        "{chunkhex}": "[0-9a-f]{1,3}",
        "{dec20}": "[0-9]{20}",
        "{dec}": "(?:0|[1-9][0-9]*)",
        "{segment}": "(?:"
        + "|".join(re.escape(name) for name in LEAKAGE_TIERED_SEGMENT_DIRS)
        + ")",
    }

    def __init__(self, pattern: str) -> None:
        self.numeric_groups: list[int] = []
        self.digest_groups: list[int] = []
        if pattern.startswith("@"):
            self.expression = re.compile(re.escape(pattern))
            return
        expression = []
        group = 0
        for part in re.split(r"(\{[a-z0-9]+\})", pattern):
            if part.startswith("{"):
                if part not in self._TOKENS:
                    raise RunnerError(f"storage pattern {pattern} has an unknown token")
                group += 1
                if part in ("{dec20}", "{dec}"):
                    self.numeric_groups.append(group)
                if part == "{hex64}":
                    self.digest_groups.append(group)
                expression.append(f"({self._TOKENS[part]})")
            else:
                expression.append(re.escape(part))
        self.expression = re.compile("".join(expression))

    def slots(self, path: str) -> tuple[str, tuple[str, ...]] | None:
        """The path's skeleton and digest-slot values, or None if it does not match.

        The skeleton keeps every literal part and every non-digest token's value; each
        `{hex64}` slot becomes the placeholder `{hex64}` and its value is returned in order.
        """

        match = self.expression.fullmatch(path)
        if match is None or any(
            int(match.group(group)) > U64_MAX for group in self.numeric_groups
        ):
            return None
        skeleton: list[str] = []
        cursor = 0
        for group in self.digest_groups:
            start, end = match.span(group)
            skeleton.extend((path[cursor:start], "{hex64}"))
            cursor = end
        skeleton.append(path[cursor:])
        return "".join(skeleton), tuple(match.group(group) for group in self.digest_groups)

    def fullmatch(self, path: str) -> bool:
        return self.slots(path) is not None


def _leakage_storage_pattern_regex(pattern: str) -> _LeakageStoragePattern:
    """Matcher of one declared storage path pattern."""

    return _LeakageStoragePattern(pattern)


_LEAKAGE_STORAGE_PATTERNS_BY_ROOT: dict[str, list[tuple[str, _LeakageStoragePattern]]] = {}


def leakage_storage_path_slots(
    root: str, component: str, path: str
) -> tuple[str, tuple[str, ...]] | None:
    """Skeleton and digest-slot values of a path that classifies as exactly `component`.

    Shared with the paired inventory-structure check
    (`private_settlement_leakage_audit.storage_inventory_structure`), which compares the
    writer-defined `{hex64}` slots only up to a consistent renaming. Returns None unless
    exactly one declared pattern of `root` matches and it belongs to `component`.
    """

    if not _LEAKAGE_STORAGE_PATTERNS_BY_ROOT:
        for candidate, candidate_root, pattern, *_rest in LEAKAGE_STORAGE_COMPONENTS:
            _LEAKAGE_STORAGE_PATTERNS_BY_ROOT.setdefault(candidate_root, []).append(
                (candidate, _leakage_storage_pattern_regex(pattern))
            )
    matches = [
        (candidate, slots)
        for candidate, expression in _LEAKAGE_STORAGE_PATTERNS_BY_ROOT.get(root, [])
        if (slots := expression.slots(path)) is not None
    ]
    if len(matches) != 1 or matches[0][0] != component:
        return None
    return matches[0][1]


def _leakage_tiered_payload_order_holds(path: str) -> bool:
    """A reused cold payload keeps its writing snapshot's name, never a later one."""

    snapshot, _segment, name = path.split("/")
    return int(name.split("-", 1)[0]) <= int(snapshot)


def _leakage_storage_root_path_canonical(path: str) -> bool:
    """A displayed root path: relative to the daemon directory, or absolute, lexically normal."""

    parts = path[1:].split("/") if path.startswith("/") else path.split("/")
    return all(part not in ("", ".", "..") for part in parts)


def _leakage_storage_file_companions(root_id: str) -> tuple[str, ...]:
    """Companion suffixes a file root's declared components name, such as `.lock`."""

    return tuple(
        pattern[len("@file") :]
        for _component, root, pattern, *_rest in LEAKAGE_STORAGE_COMPONENTS
        if root == root_id and pattern.startswith("@file") and pattern != "@file"
    )


def _leakage_storage_owner(
    roots: Sequence[tuple[str, str, str | None]], peer_path: str
) -> tuple[str, str] | None:
    """The harness's owner rule: a file root or companion, else the deepest directory root."""

    for root_id, kind, path in roots:
        if kind != "file" or path is None:
            continue
        if peer_path == path:
            return root_id, "@file"
        for suffix in _leakage_storage_file_companions(root_id):
            if peer_path == path + suffix:
                return root_id, f"@file{suffix}"
    owners = [
        (len(path.split("/")), root_id, path)
        for root_id, kind, path in roots
        if kind == "directory" and path is not None and peer_path.startswith(path + "/")
    ]
    if not owners:
        return None
    _depth, root_id, path = max(owners)
    return root_id, peer_path[len(path) + 1 :]


def _leakage_storage_peer_path(kind: str, root_path: str, path: str) -> str | None:
    """The daemon-relative path of one file from its recorded root, kind and name."""

    if kind == "file":
        return root_path + path[len("@file") :] if path.startswith("@file") else None
    return f"{root_path}/{path}"


def _validate_leakage_storage_inventories(
    archive: Path,
    groups: Mapping[str, Mapping[str, Any]],
    participants: int,
    expected_peers: int,
) -> dict[str, int]:
    """Replay every validator's storage inventory against the declared components.

    Each listed file must match exactly the component it names below a present root;
    its disposition follows from its size and class; every mandatory component must be
    present (or exported); the snapshot pointer must name a complete generation; and the
    exported files of all validators must be exactly the retained storage-group rows,
    byte for byte.
    """

    rows = groups["storage_inventory"]["rows"]
    if expected_peers != (participants + 1) * VALIDATORS_PER_DATASPACE or [
        row["relative_path"] for row in rows
    ] != [f"peer-{index:03}.json" for index in range(expected_peers)]:
        raise RunnerError("restricted storage inventory does not cover every validator")
    committee = set(range(VALIDATORS_PER_DATASPACE, expected_peers))
    components: dict[str, tuple[str, str, str]] = {}
    patterns: list[tuple[str, str, _LeakageStoragePattern]] = []
    for component, root, pattern, group, klass, requirement in LEAKAGE_STORAGE_COMPONENTS:
        if components.setdefault(component, (group, klass, requirement)) != (
            group,
            klass,
            requirement,
        ):
            raise RunnerError(f"storage component {component} is declared inconsistently")
        patterns.append((component, root, _leakage_storage_pattern_regex(pattern)))
    snapshot_rows = {
        row["relative_path"]: row for row in groups["snapshot_artifact"]["rows"]
    }
    exported: dict[tuple[str, str], tuple[int, str]] = {}
    totals = {"files": 0, "exported": 0, "empty": 0, "withheld_secret": 0}
    for peer_index, row in enumerate(rows):
        label = f"storage inventory peer {peer_index}"
        try:
            text = _read_restricted_archive_row(archive, row).decode("utf-8")
        except UnicodeError as error:
            raise RunnerError(f"{label} is not UTF-8") from error
        document = exact_fields(
            strict_json_loads(text, label),
            {
                "version",
                "peer_index",
                "participant_committee_member",
                "roots",
                "files",
                "components",
            },
            label,
        )
        if (
            bounded_integer(document["version"], 1, 1_000, f"{label}.version")
            != LEAKAGE_STORAGE_INVENTORY_VERSION
        ):
            raise RunnerError(f"{label} has an unsupported version")
        if bounded_integer(
            document["peer_index"], 0, expected_peers - 1, f"{label}.peer_index"
        ) != peer_index or document["participant_committee_member"] is not (
            peer_index in committee
        ):
            raise RunnerError(f"{label} names the wrong validator or committee membership")
        roots = document["roots"]
        if not isinstance(roots, list) or len(roots) != len(LEAKAGE_STORAGE_ROOTS):
            raise RunnerError(f"{label} does not list every storage root")
        present_roots: set[str] = set()
        root_paths: list[tuple[str, str, str | None]] = []
        for (root_id, config_key, kind), item in zip(LEAKAGE_STORAGE_ROOTS, roots):
            root = exact_fields(
                item, {"id", "config_key", "kind", "path", "present"}, f"{label}.roots"
            )
            path = root["path"]
            if (
                (root["id"], root["config_key"], root["kind"]) != (root_id, config_key, kind)
                or not isinstance(root["present"], bool)
                or (
                    path is not None
                    and (
                        not isinstance(path, str)
                        or not path
                        or not _leakage_storage_root_path_canonical(path)
                    )
                )
                or (root["present"] and path is None)
            ):
                raise RunnerError(f"{label} storage root {root_id} is not canonical")
            if root["present"]:
                present_roots.add(root_id)
            root_paths.append((root_id, kind, path))
        resolved = [path for _root_id, _kind, path in root_paths if path is not None]
        if len(set(resolved)) != len(resolved):
            raise RunnerError(f"{label} storage roots resolve to the same path")
        root_entries = {root_id: (kind, path) for root_id, kind, path in root_paths}
        files = document["files"]
        if not isinstance(files, list) or not files or len(files) > MAX_OBSERVATION_COUNT:
            raise RunnerError(f"{label} file list is empty or outside its bound")
        seen: set[tuple[str, str]] = set()
        ordinals: dict[str, int] = {}
        counts = {component: [0, 0] for component in components}
        generations: dict[str, set[str]] = {}
        pointer_path: str | None = None
        previous_order: tuple[str, ...] | None = None
        for file_index, item in enumerate(files):
            file_label = f"{label}.files[{file_index}]"
            file = exact_fields(
                item,
                {
                    "root",
                    "path",
                    "peer_path",
                    "component",
                    "group",
                    "class",
                    "disposition",
                    "bytes",
                    "sha256",
                    "archive_path",
                },
                file_label,
            )
            component = file["component"]
            if component not in components or not isinstance(file["path"], str):
                raise RunnerError(f"{file_label} names an undeclared storage component")
            group, klass, _requirement = components[component]
            matches = [
                candidate
                for candidate, root, expression in patterns
                if root == file["root"] and expression.fullmatch(file["path"])
            ]
            if matches != [component] or (
                component == "tiered_state_cold_payload"
                and not _leakage_tiered_payload_order_holds(file["path"])
            ):
                raise RunnerError(f"{file_label} path does not classify as {component}")
            if file["root"] not in present_roots:
                raise RunnerError(f"{file_label} lies below an absent storage root")
            if (file["group"], file["class"]) != (group, klass) or not (
                isinstance(file["peer_path"], str) and file["peer_path"]
            ):
                raise RunnerError(f"{file_label} misstates its component")
            root_kind, root_path = root_entries[file["root"]]
            if (
                root_path is None
                or file["peer_path"] != _leakage_storage_peer_path(root_kind, root_path, file["path"])
                or _leakage_storage_owner(root_paths, file["peer_path"])
                != (file["root"], file["path"])
            ):
                raise RunnerError(f"{file_label} peer path does not follow from its root")
            identity = (file["root"], file["path"])
            if identity in seen:
                raise RunnerError(f"{file_label} is listed twice")
            seen.add(identity)
            order = tuple(file["peer_path"].split("/"))
            if previous_order is not None and order <= previous_order:
                raise RunnerError(f"{file_label} is out of canonical path order")
            previous_order = order
            size = bounded_integer(
                file["bytes"], 0, leakage_audit.DEFAULT_MAX_FILE_BYTES, f"{file_label}.bytes"
            )
            counts[component][0] += 1
            if size == 0:
                disposition = "empty"
            elif klass == "secret":
                disposition = "withheld_secret"
            else:
                disposition = "exported"
            if file["disposition"] != disposition:
                raise RunnerError(f"{file_label} has a false disposition")
            totals["files"] += 1
            totals[disposition] += 1
            if disposition == "exported":
                ordinal = ordinals.get(component, 0)
                ordinals[component] = ordinal + 1
                archive_path = f"{component}/peer-{peer_index:03}/{ordinal:06}"
                if (
                    file["archive_path"] != archive_path
                    or not isinstance(file["sha256"], str)
                    or SHA256.fullmatch(file["sha256"]) is None
                ):
                    raise RunnerError(f"{file_label} has a false archive binding")
                exported[(group, archive_path)] = (size, file["sha256"])
                counts[component][1] += 1
            elif file["archive_path"] is not None or file["sha256"] is not None:
                raise RunnerError(f"{file_label} binds an empty or secret file")
            if component == "snapshot_generation":
                if size == 0:
                    raise RunnerError(f"{file_label} is an empty snapshot artifact")
                _generations, generation, name = file["path"].split("/")
                generations.setdefault(generation, set()).add(name)
            if component == "snapshot_current_pointer" and disposition == "exported":
                pointer_path = file["archive_path"]
        component_rows = document["components"]
        if not isinstance(component_rows, list) or len(component_rows) != len(components):
            raise RunnerError(f"{label} does not list every storage component")
        for component, item in zip(components, component_rows):
            group, klass, requirement = components[component]
            files_count, exported_count = counts[component]
            entry = exact_fields(
                item,
                {"id", "group", "class", "requirement", "files", "exported"},
                f"{label}.components",
            )
            if any(
                isinstance(entry[count], bool) or not isinstance(entry[count], int)
                for count in ("files", "exported")
            ) or entry != {
                "id": component,
                "group": group,
                "class": klass,
                "requirement": requirement,
                "files": files_count,
                "exported": exported_count,
            }:
                raise RunnerError(f"{label} component {component} summary is false")
            satisfied = {
                "optional": True,
                "present": files_count > 0,
                "exported": exported_count > 0,
                "committee_exported": peer_index not in committee or exported_count > 0,
            }[requirement]
            if not satisfied:
                raise RunnerError(
                    f"{label} lacks the mandatory storage component {component}"
                )
        if (
            not generations
            or any(names != LEAKAGE_SNAPSHOT_GENERATION_FILES for names in generations.values())
            or pointer_path is None
            or pointer_path not in snapshot_rows
        ):
            raise RunnerError(f"{label} snapshot store is incomplete")
        try:
            pointer = _read_restricted_archive_row(archive, snapshot_rows[pointer_path]).decode(
                "ascii"
            )
        except UnicodeError as error:
            raise RunnerError(f"{label} snapshot pointer is not ASCII") from error
        if (
            not pointer.endswith("\n")
            or SHA256.fullmatch(pointer[:-1]) is None
            or pointer[:-1] not in generations
        ):
            raise RunnerError(f"{label} snapshot pointer names no retained generation")
    retained = {
        (surface, row["relative_path"]): (row["source_bytes"], row["source_sha256"])
        for surface in LEAKAGE_STORAGE_GROUP_KINDS
        for row in groups[surface]["rows"]
    }
    if retained != exported:
        raise RunnerError(
            "restricted storage groups differ from the validators' storage inventories"
        )
    return totals


def _validate_leakage_digest_derivative(
    path: Path, expected_kind: str
) -> tuple[int, int, list[dict[str, Any]]]:
    """Validate a storage group's public frame holds component ids and digests only."""

    descriptor, metadata = _open_regular_nofollow(path)
    try:
        with os.fdopen(descriptor, "rb") as stream:
            if _read_exact_stream(
                stream,
                len(LEAKAGE_ARTIFACT_FRAME_DOMAIN_V2),
                "leakage digest derivative",
            ) != LEAKAGE_ARTIFACT_FRAME_DOMAIN_V2:
                raise RunnerError("leakage digest derivative has the wrong domain")
            kind_length = struct.unpack(
                "<H", _read_exact_stream(stream, 2, "leakage derivative kind length")
            )[0]
            if kind_length == 0 or kind_length > 32:
                raise RunnerError("leakage digest derivative kind is outside its bound")
            try:
                kind = _read_exact_stream(
                    stream, kind_length, "leakage derivative kind"
                ).decode("ascii")
            except UnicodeError as error:
                raise RunnerError("leakage digest derivative kind is not ASCII") from error
            if kind != expected_kind:
                raise RunnerError("leakage digest derivative kind was substituted")
            count = struct.unpack(
                "<I", _read_exact_stream(stream, 4, "leakage derivative count")
            )[0]
            if count == 0 or count > 100_000:
                raise RunnerError("leakage digest derivative count is outside its bound")
            total_source_bytes = 0
            rows: list[dict[str, Any]] = []
            for index in range(count):
                ordinal = struct.unpack(
                    "<I",
                    _read_exact_stream(stream, 4, f"leakage derivative[{index}] ordinal"),
                )[0]
                component_length = struct.unpack(
                    "<H",
                    _read_exact_stream(
                        stream, 2, f"leakage derivative[{index}] component length"
                    ),
                )[0]
                if component_length == 0 or component_length > 64:
                    raise RunnerError(
                        "leakage digest derivative component is outside its bound"
                    )
                try:
                    component = _read_exact_stream(
                        stream,
                        component_length,
                        f"leakage derivative[{index}] component",
                    ).decode("ascii")
                except UnicodeError as error:
                    raise RunnerError(
                        "leakage digest derivative component is not ASCII"
                    ) from error
                if _leakage_storage_component_group(component) != _leakage_storage_kind_group(
                    expected_kind
                ):
                    raise RunnerError(
                        "leakage digest derivative row names a component outside its group"
                    )
                path_digest = _read_exact_stream(
                    stream, 32, f"leakage derivative[{index}] path digest"
                )
                source_bytes = struct.unpack(
                    "<Q",
                    _read_exact_stream(stream, 8, f"leakage derivative[{index}] size"),
                )[0]
                source_digest = _read_exact_stream(
                    stream, 32, f"leakage derivative[{index}] source digest"
                )
                if (
                    ordinal != index
                    or path_digest == bytes(32)
                    or source_bytes == 0
                    or source_digest == bytes(32)
                ):
                    raise RunnerError("leakage digest derivative row is invalid")
                total_source_bytes += source_bytes
                if total_source_bytes > leakage_audit.DEFAULT_MAX_TOTAL_BYTES:
                    raise RunnerError("leakage derivative source total exceeds its bound")
                rows.append(
                    {
                        "component": component,
                        "path_sha256": path_digest.hex(),
                        "source_bytes": source_bytes,
                        "source_sha256": source_digest.hex(),
                    }
                )
            if stream.read(1):
                raise RunnerError("leakage digest derivative has trailing bytes")
            final_metadata = os.fstat(stream.fileno())
    finally:
        try:
            os.close(descriptor)
        except OSError:
            pass
    stable = ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")
    if any(
        getattr(metadata, field) != getattr(final_metadata, field) for field in stable
    ):
        raise RunnerError("leakage digest derivative changed during replay")
    return count, total_source_bytes, rows


def _validate_restricted_leakage_source_archive(
    path: Path,
) -> dict[str, dict[str, Any]]:
    """Replay the retained raw-source archive into per-surface bindings."""

    descriptor, metadata = _open_regular_nofollow(path)
    rows: list[dict[str, Any]] = []
    try:
        with os.fdopen(descriptor, "rb", closefd=False) as stream:
            if _read_exact_stream(
                stream,
                len(LEAKAGE_RESTRICTED_SOURCE_DOMAIN_V2),
                "restricted leakage source domain",
            ) != LEAKAGE_RESTRICTED_SOURCE_DOMAIN_V2:
                raise RunnerError("restricted leakage source archive has the wrong domain")
            count = struct.unpack(
                "<I", _read_exact_stream(stream, 4, "restricted source count")
            )[0]
            if count == 0 or count > 100_000:
                raise RunnerError("restricted leakage source count is outside its bound")
            previous: tuple[str, str] | None = None
            total_source_bytes = 0
            for index in range(count):
                ordinal = struct.unpack(
                    "<I",
                    _read_exact_stream(stream, 4, f"restricted source[{index}] ordinal"),
                )[0]
                surface_length = struct.unpack(
                    "<H",
                    _read_exact_stream(
                        stream, 2, f"restricted source[{index}] surface length"
                    ),
                )[0]
                if surface_length == 0 or surface_length > 64:
                    raise RunnerError("restricted leakage source surface is outside its bound")
                try:
                    surface = _read_exact_stream(
                        stream,
                        surface_length,
                        f"restricted source[{index}] surface",
                    ).decode("ascii")
                except UnicodeError as error:
                    raise RunnerError("restricted leakage source surface is not ASCII") from error
                if not re.fullmatch(r"[a-z_]+", surface):
                    raise RunnerError("restricted leakage source surface is non-canonical")
                path_length = struct.unpack(
                    "<I",
                    _read_exact_stream(
                        stream, 4, f"restricted source[{index}] path length"
                    ),
                )[0]
                if path_length == 0 or path_length > 4_096:
                    raise RunnerError("restricted leakage source path is outside its bound")
                try:
                    relative = _read_exact_stream(
                        stream, path_length, f"restricted source[{index}] path"
                    ).decode("utf-8")
                except UnicodeError as error:
                    raise RunnerError("restricted leakage source path is not UTF-8") from error
                if (
                    PurePosixPath(relative).is_absolute()
                    or PurePosixPath(relative).as_posix() != relative
                    or any(part in ("", ".", "..") for part in relative.split("/"))
                ):
                    raise RunnerError("restricted leakage source path is non-canonical")
                source_bytes = struct.unpack(
                    "<Q",
                    _read_exact_stream(
                        stream, 8, f"restricted source[{index}] byte length"
                    ),
                )[0]
                if source_bytes == 0 or source_bytes > leakage_audit.DEFAULT_MAX_FILE_BYTES:
                    raise RunnerError("restricted leakage source bytes are outside their bound")
                identity = (surface, relative)
                if ordinal != index or (previous is not None and identity <= previous):
                    raise RunnerError("restricted leakage sources are not uniquely ordered")
                previous = identity
                source_offset = stream.tell()
                digest = hashlib.sha256()
                remaining = source_bytes
                while remaining:
                    chunk = stream.read(min(remaining, 1024 * 1024))
                    if not chunk:
                        raise RunnerError(f"restricted source[{index}] is truncated")
                    digest.update(chunk)
                    remaining -= len(chunk)
                total_source_bytes += source_bytes
                if total_source_bytes > leakage_audit.DEFAULT_MAX_TOTAL_BYTES:
                    raise RunnerError("restricted leakage sources exceed their total bound")
                rows.append(
                    {
                        "surface": surface,
                        "relative_path": relative,
                        "source_offset": source_offset,
                        "source_bytes": source_bytes,
                        "source_sha256": digest.hexdigest(),
                    }
                )
            if stream.read(1):
                raise RunnerError("restricted leakage source archive has trailing bytes")
            final_metadata = os.fstat(stream.fileno())
    finally:
        os.close(descriptor)
    stable = ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")
    if any(
        getattr(metadata, field) != getattr(final_metadata, field) for field in stable
    ):
        raise RunnerError("restricted leakage source archive changed during replay")

    grouped_rows: dict[str, list[dict[str, Any]]] = {}
    for row in rows:
        grouped_rows.setdefault(row["surface"], []).append(row)
    replay_descriptor, replay_metadata = _open_regular_nofollow(path)
    if any(
        getattr(metadata, field) != getattr(replay_metadata, field) for field in stable
    ):
        os.close(replay_descriptor)
        raise RunnerError("restricted leakage source archive changed before binding replay")
    groups: dict[str, dict[str, Any]] = {}
    try:
        with os.fdopen(replay_descriptor, "rb", closefd=False) as stream:
            for surface, surface_rows in grouped_rows.items():
                binding = hashlib.sha256()
                binding.update(b"iroha:aps-leakage-source-binding:v1\0")
                binding.update(struct.pack("<Q", len(surface_rows)))
                source_total = 0
                for row in surface_rows:
                    stream.seek(row["source_offset"])
                    source_bytes = row["source_bytes"]
                    binding.update(struct.pack("<Q", source_bytes))
                    remaining = source_bytes
                    while remaining:
                        chunk = stream.read(min(remaining, 1024 * 1024))
                        if not chunk:
                            raise RunnerError("restricted leakage source changed during binding")
                        binding.update(chunk)
                        remaining -= len(chunk)
                    source_total += source_bytes
                groups[surface] = {
                    "source_sha256": binding.hexdigest(),
                    "source_bytes": source_total,
                    "source_count": len(surface_rows),
                    "rows": [
                        {
                            "relative_path": row["relative_path"],
                            "source_offset": row["source_offset"],
                            "source_sha256": row["source_sha256"],
                            "source_bytes": row["source_bytes"],
                        }
                        for row in surface_rows
                    ],
                }
            replay_final = os.fstat(stream.fileno())
    finally:
        os.close(replay_descriptor)
    if any(
        getattr(metadata, field) != getattr(replay_final, field) for field in stable
    ):
        raise RunnerError("restricted leakage source archive changed during binding replay")
    return groups


def _single_file_source_binding(path: Path) -> dict[str, Any]:
    """Recompute the Rust one-source binding over one stable archived file."""

    descriptor, metadata = _open_regular_nofollow(path)
    digest = hashlib.sha256()
    digest.update(b"iroha:aps-leakage-source-binding:v1\0")
    digest.update(struct.pack("<Q", 1))
    digest.update(struct.pack("<Q", metadata.st_size))
    consumed = 0
    try:
        with os.fdopen(descriptor, "rb", closefd=False) as stream:
            while chunk := stream.read(1024 * 1024):
                digest.update(chunk)
                consumed += len(chunk)
            final_metadata = os.fstat(stream.fileno())
    finally:
        os.close(descriptor)
    stable = ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")
    if consumed != metadata.st_size or any(
        getattr(metadata, field) != getattr(final_metadata, field) for field in stable
    ):
        raise RunnerError("restricted leakage source archive changed while bound")
    return {
        "source_sha256": digest.hexdigest(),
        "source_bytes": consumed,
        "source_count": 1,
    }


def _read_restricted_archive_row(path: Path, row: Mapping[str, Any]) -> bytes:
    descriptor, metadata = _open_regular_nofollow(path)
    offset = bounded_integer(
        row["source_offset"], 1, metadata.st_size, "restricted source offset"
    )
    length = bounded_integer(
        row["source_bytes"],
        1,
        leakage_audit.DEFAULT_MAX_FILE_BYTES,
        "restricted source bytes",
    )
    if offset + length > metadata.st_size:
        os.close(descriptor)
        raise RunnerError("restricted source row escapes its archive")
    try:
        with os.fdopen(descriptor, "rb", closefd=False) as stream:
            stream.seek(offset)
            raw = _read_exact_stream(stream, length, "restricted source row")
            final_metadata = os.fstat(stream.fileno())
    finally:
        os.close(descriptor)
    stable = ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")
    if any(
        getattr(metadata, field) != getattr(final_metadata, field) for field in stable
    ):
        raise RunnerError("restricted source archive changed while a row was read")
    if hashlib.sha256(raw).hexdigest() != row["source_sha256"]:
        raise RunnerError("restricted source row digest is false")
    return raw


def _validate_leakage_atomicity_observations(
    archive: Path,
    rows: Sequence[Mapping[str, Any]],
    participants: int,
    expected_peers: int,
) -> int:
    """Independently replay every retained full-topology atomicity observation."""

    if (
        expected_peers != (participants + 1) * VALIDATORS_PER_DATASPACE
        or len(rows) != expected_peers
    ):
        raise RunnerError("restricted atomicity evidence omits validators")
    count_fields = {
        "governance",
        "pools",
        "roots",
        "nullifiers",
        "commitments",
        "encrypted_outputs",
        "replay_markers",
        "receipts",
        "abort_markers",
        "staged_pool_heads",
        "staged_nullifiers",
        "staged_output_commitments",
        "replicated_staged_locks",
        "staged_locks",
    }
    expected_deltas = {
        "roots": participants,
        "nullifiers": participants * 2,
        "commitments": participants * 3,
        "encrypted_outputs": participants * 3,
        "replay_markers": 1,
        "receipts": 1,
    }
    total_checks = 0
    final_ledgers: set[str] = set()
    baseline_states: set[tuple[str, str, str, tuple[tuple[str, int], ...]]] = set()
    final_states: set[tuple[str, str, str, tuple[tuple[str, int], ...]]] = set()
    registered_states: list[
        tuple[
            tuple[str, str, str, tuple[tuple[str, int], ...]],
            int,
            int,
            int,
        ]
    ] = []
    for peer_index, row in enumerate(rows):
        try:
            document_text = _read_restricted_archive_row(archive, row).decode("utf-8")
        except UnicodeError as error:
            raise RunnerError("atomicity evidence is not UTF-8") from error
        document = strict_json_loads(
            document_text, f"atomicity evidence peer {peer_index}"
        )
        document = exact_fields(
            document,
            {"version", "peer_index", "registered", "observations"},
            f"atomicity evidence peer {peer_index}",
        )
        registered_state = _validate_fault_state_response(
            document["registered"],
            label=f"atomicity evidence peer {peer_index}.registered",
            expected_peer_index=peer_index,
        )
        registered_height = bounded_integer(
            document["registered"]["height"],
            1,
            MAX_OBSERVATION_COUNT,
            "registered atomicity observation height",
        )
        observations = document["observations"]
        if (
            document["version"] != 1
            or document["peer_index"] != peer_index
            or not isinstance(observations, list)
            or len(observations) < 3
        ):
            raise RunnerError("atomicity evidence has an invalid peer sequence")
        baseline_counts: dict[str, int] | None = None
        baseline_ledger: str | None = None
        finalized = 0
        peer_final_ledger: str | None = None
        empty_replicated_staged_commitment: str | None = None
        empty_staged_commitment: str | None = None
        previous_height: int | None = None
        first_height: int | None = None
        peer_final_state: tuple[str, str, str, tuple[tuple[str, int], ...]] | None = None
        previous_final_local = None
        for observation_index, item in enumerate(observations):
            observation = exact_fields(
                item,
                {
                    "peer_index",
                    "response_sha256",
                    "response_hex",
                    "height",
                    "commitment",
                    "ledger_commitment",
                    "replicated_staged_lock_commitment",
                    "staged_lock_commitment",
                    "counts",
                },
                f"atomicity peer {peer_index} observation {observation_index}",
            )
            if observation["peer_index"] != peer_index:
                raise RunnerError("atomicity observation changed validator identity")
            height = bounded_integer(
                observation["height"],
                0,
                MAX_OBSERVATION_COUNT,
                "atomicity observation height",
            )
            if previous_height is not None and height < previous_height:
                raise RunnerError("atomicity observation heights are not nondecreasing")
            if first_height is None:
                first_height = height
            previous_height = height
            for field in (
                "commitment",
                "ledger_commitment",
                "replicated_staged_lock_commitment",
                "staged_lock_commitment",
            ):
                canonical_iroha_hash_body(
                    observation[field], f"atomicity observation {field}"
                )
            response, response_document = _decode_bound_evidence_json_hex(
                observation["response_hex"],
                f"atomicity response peer {peer_index} observation {observation_index}",
            )
            if (
                hashlib.sha256(response).hexdigest() != observation["response_sha256"]
            ):
                raise RunnerError("atomicity observation response binding is false")
            response_document = exact_fields(
                response_document,
                {
                    "format_version",
                    "height",
                    "commitment",
                    "ledger_commitment",
                    "replicated_staged_lock_commitment",
                    "staged_lock_commitment",
                    "counts",
                },
                f"atomicity response peer {peer_index} observation {observation_index}",
            )
            if (
                response_document["format_version"] != 1
                or response_document["height"] != observation["height"]
                or response_document["commitment"] != observation["commitment"]
                or response_document["ledger_commitment"]
                != observation["ledger_commitment"]
                or response_document["replicated_staged_lock_commitment"]
                != observation["replicated_staged_lock_commitment"]
                or response_document["staged_lock_commitment"]
                != observation["staged_lock_commitment"]
                or response_document["counts"] != observation["counts"]
            ):
                raise RunnerError("atomicity observation projection differs from its raw response")
            counts = observation["counts"]
            if not isinstance(counts, dict) or set(counts) != count_fields:
                raise RunnerError("atomicity observation count vector is incomplete")
            normalized = {
                name: bounded_integer(
                    counts[name], 0, MAX_OBSERVATION_COUNT, f"atomicity.counts.{name}"
                )
                for name in count_fields
            }
            staged_pool_heads = normalized["staged_pool_heads"]
            staged_nullifiers = normalized["staged_nullifiers"]
            staged_outputs = normalized["staged_output_commitments"]
            staged_total = normalized["staged_locks"]
            replicated_staged_total = normalized["replicated_staged_locks"]
            if (
                staged_pool_heads > participants
                or staged_nullifiers != staged_pool_heads * 2
                or staged_outputs != staged_pool_heads * 3
                or staged_total
                != staged_pool_heads + staged_nullifiers + staged_outputs
            ):
                raise RunnerError("atomicity observation has an impossible staged-lock shape")
            if replicated_staged_total not in (0, 1 + participants * 9):
                raise RunnerError(
                    "atomicity observation has an impossible replicated staged-lock shape"
                )
            if replicated_staged_total == 0:
                if empty_replicated_staged_commitment is None:
                    empty_replicated_staged_commitment = observation[
                        "replicated_staged_lock_commitment"
                    ]
                elif (
                    observation["replicated_staged_lock_commitment"]
                    != empty_replicated_staged_commitment
                ):
                    raise RunnerError(
                        "empty replicated staged-lock commitment changed during observation"
                    )
            elif (
                empty_replicated_staged_commitment is not None
                and observation["replicated_staged_lock_commitment"]
                == empty_replicated_staged_commitment
            ):
                raise RunnerError(
                    "non-empty replicated staged locks reused the empty commitment"
                )
            if staged_total == 0:
                if empty_staged_commitment is None:
                    empty_staged_commitment = observation["staged_lock_commitment"]
                elif observation["staged_lock_commitment"] != empty_staged_commitment:
                    raise RunnerError("empty staged-lock commitment changed during observation")
            elif (
                empty_staged_commitment is not None
                and observation["staged_lock_commitment"] == empty_staged_commitment
            ):
                raise RunnerError("non-empty staged locks reused the empty commitment")
            ledger_normalized = {
                name: value
                for name, value in normalized.items()
                if name
                not in {
                    "staged_pool_heads",
                    "staged_nullifiers",
                    "staged_output_commitments",
                    "replicated_staged_locks",
                    "staged_locks",
                }
            }
            if baseline_counts is None:
                if (
                    staged_total != 0
                    or replicated_staged_total != 0
                    or empty_staged_commitment is None
                    or empty_replicated_staged_commitment is None
                ):
                    raise RunnerError("atomicity baseline contains staged locks")
                baseline_counts = ledger_normalized
                baseline_ledger = observation["ledger_commitment"]
                baseline_states.add(
                    (
                        baseline_ledger,
                        empty_replicated_staged_commitment,
                        empty_staged_commitment,
                        tuple(sorted(ledger_normalized.items())),
                    )
                )
                continue
            if (
                ledger_normalized == baseline_counts
                and observation["ledger_commitment"] == baseline_ledger
            ):
                if finalized:
                    raise RunnerError("atomicity evidence reverted after observing finalization")
                continue
            if observation["ledger_commitment"] == baseline_ledger:
                raise RunnerError("atomicity counts changed without a ledger transition")
            for name, delta in expected_deltas.items():
                if ledger_normalized[name] != baseline_counts[name] + delta:
                    raise RunnerError(
                        f"atomicity observation exposed a partial {name} transition"
                    )
            for name in ("governance", "pools", "abort_markers"):
                if ledger_normalized[name] != baseline_counts[name]:
                    raise RunnerError(
                        f"atomicity observation changed {name} outside finalization"
                    )
            if (
                replicated_staged_total != 0
                or observation["replicated_staged_lock_commitment"]
                != empty_replicated_staged_commitment
            ):
                raise RunnerError("finalized atomicity observation retained replicated staged locks")
            current_local = (staged_total, observation["staged_lock_commitment"])
            if previous_final_local is not None and (
                    current_local[0] > previous_final_local[0]
                    or (current_local[0] == previous_final_local[0]
                        and current_local[1] != previous_final_local[1])):
                raise RunnerError("local staging increased or changed after financial finality")
            previous_final_local = current_local
            if peer_final_ledger is None:
                peer_final_ledger = observation["ledger_commitment"]
            elif peer_final_ledger != observation["ledger_commitment"]:
                raise RunnerError("atomicity evidence contains multiple finalized states")
            finalized += 1
            if staged_total != 0:
                continue
            current_final_state = (
                observation["ledger_commitment"],
                observation["replicated_staged_lock_commitment"],
                observation["staged_lock_commitment"],
                tuple(sorted(normalized.items())),
            )
            if peer_final_state is None:
                peer_final_state = current_final_state
            elif peer_final_state != current_final_state:
                raise RunnerError("atomicity evidence contains divergent finalized state")
        if finalized == 0:
            raise RunnerError("atomicity evidence never observed finalization")
        if peer_final_ledger is None:
            raise RunnerError("atomicity evidence lacks a finalized ledger binding")
        final_ledgers.add(peer_final_ledger)
        if peer_final_state is None:
            raise RunnerError("finalized atomicity evidence retained staged locks without a complete final state")
        final_states.add(peer_final_state)
        if first_height is None or previous_height is None:
            raise RunnerError("atomicity evidence lacks a complete height interval")
        registered_states.append(
            (registered_state, registered_height, first_height, previous_height)
        )
        total_checks += len(observations)
    if len(baseline_states) != 1:
        raise RunnerError("atomicity evidence validators disagree on baseline state")
    if len(final_ledgers) != 1 or len(final_states) != 1:
        raise RunnerError("atomicity evidence validators disagree on final state")
    baseline_ledger, empty_replicated, empty_local, baseline_counts_tuple = next(
        iter(baseline_states)
    )
    baseline_counts = dict(baseline_counts_tuple)
    expected_replicated = 1 + participants * 9
    replicated_commitment: str | None = None
    committee_commitments: dict[int, str] = {}
    for peer_index, (
        (ledger, registered_replicated, registered_local, counts_tuple),
        registered_height,
        first_height,
        last_height,
    ) in enumerate(registered_states):
        counts = dict(counts_tuple)
        if not first_height <= registered_height <= last_height:
            raise RunnerError(
                "registered Prepare-lock observation escapes the retained atomicity interval"
            )
        if (
            ledger != baseline_ledger
            or any(counts[field] != baseline_counts[field] for field in baseline_counts)
            or counts["replicated_staged_locks"] != expected_replicated
            or registered_replicated == empty_replicated
        ):
            raise RunnerError(
                "atomicity evidence lacks one complete registered replicated Prepare lock"
            )
        if replicated_commitment is None:
            replicated_commitment = registered_replicated
        elif registered_replicated != replicated_commitment:
            raise RunnerError(
                "atomicity evidence has divergent registered replicated Prepare locks"
            )
        if peer_index < VALIDATORS_PER_DATASPACE:
            if (
                counts["staged_pool_heads"] != 0
                or counts["staged_nullifiers"] != 0
                or counts["staged_output_commitments"] != 0
                or counts["staged_locks"] != 0
                or registered_local != empty_local
            ):
                raise RunnerError(
                    "atomicity evidence gives a global validator a committee-local lock"
                )
            continue
        if (
            counts["staged_pool_heads"] != 1
            or counts["staged_nullifiers"] != 2
            or counts["staged_output_commitments"] != 3
            or counts["staged_locks"] != 6
            or registered_local == empty_local
        ):
            raise RunnerError(
                "atomicity evidence lacks one complete registered committee-local leg lock"
            )
        committee = (
            peer_index - VALIDATORS_PER_DATASPACE
        ) // VALIDATORS_PER_DATASPACE
        existing = committee_commitments.setdefault(committee, registered_local)
        if existing != registered_local:
            raise RunnerError(
                "atomicity evidence has divergent registered committee-local locks"
            )
    if len(committee_commitments) != participants:
        raise RunnerError("atomicity evidence omits a registered participant committee")
    return total_checks


def _leakage_json_records(
    path: Path,
    *,
    label: str,
    fields: set[str],
    expected_peers: int | None = None,
) -> list[dict[str, Any]]:
    before = file_binding(path)
    document = read_json_file(path, label)
    if file_binding(path) != before:
        raise RunnerError(f"{label} changed during source replay")
    root = exact_fields(document, {"version", "records"}, label)
    if root["version"] != VERSION or not isinstance(root["records"], list) or not root["records"]:
        raise RunnerError(f"{label} has an invalid or empty record inventory")
    rows = [
        exact_fields(row, fields, f"{label}.records[{index}]")
        for index, row in enumerate(root["records"])
    ]
    if expected_peers is not None:
        indexes = [row["peer_index"] for row in rows]
        if indexes != list(range(expected_peers)):
            raise RunnerError(f"{label} does not cover every validator exactly once")
    for index, row in enumerate(rows):
        if isinstance(row["peer_index"], bool) or not isinstance(row["peer_index"], int):
            raise RunnerError(f"{label}.records[{index}].peer_index is invalid")
        for key, value in row.items():
            if key.endswith("sha256"):
                if not isinstance(value, str) or SHA256.fullmatch(value) is None or value == "0" * 64:
                    raise RunnerError(f"{label}.records[{index}].{key} is invalid")
            if key.endswith("bytes") and (
                isinstance(value, bool)
                or not isinstance(value, int)
                or value < (1 if key == "source_bytes" else 0)
            ):
                raise RunnerError(f"{label}.records[{index}].{key} is invalid")
    return rows


def derive_leakage_nonpacket_counts(evidence_dir: Path) -> dict[str, int]:
    """Independently replay the five non-packet count channels from final files."""

    peer_count = (PRIMARY_PARTICIPANTS + 1) * VALIDATORS_PER_DATASPACE
    block_path = regular_file_under(
        evidence_dir, PurePosixPath(SURFACE_FILES["block_wire_capture"]), "block capture"
    )
    events = _leakage_json_records(
        regular_file_under(
            evidence_dir, PurePosixPath(SURFACE_FILES["event_capture"]), "event capture"
        ),
        label="leakage events",
        fields={
            "peer_index",
            "source_sha256",
            "source_bytes",
        },
    )
    if len(events) != 1 or events[0]["peer_index"] != 0:
        raise RunnerError("leakage event capture is not one retained carrier event")
    queries = _leakage_json_records(
        regular_file_under(
            evidence_dir, PurePosixPath(SURFACE_FILES["query_capture"]), "query capture"
        ),
        label="leakage queries",
        fields={
            "peer_index",
            "source_sha256",
            "source_bytes",
        },
        expected_peers=peer_count,
    )
    logs = _leakage_json_records(
        regular_file_under(
            evidence_dir, PurePosixPath(SURFACE_FILES["operator_log"]), "operator capture"
        ),
        label="leakage operator logs",
        fields={
            "peer_index",
            "stdout_sha256",
            "stderr_sha256",
            "stdout_bytes",
            "stderr_bytes",
        },
        expected_peers=peer_count,
    )
    if any(row["stdout_bytes"] + row["stderr_bytes"] <= 0 for row in logs):
        raise RunnerError("leakage operator capture has an empty validator source")
    telemetry = _leakage_json_records(
        regular_file_under(
            evidence_dir,
            PurePosixPath(SURFACE_FILES["telemetry_capture"]),
            "telemetry capture",
        ),
        label="leakage telemetry",
        fields={
            "peer_index",
            "status_sha256",
            "status_bytes",
            "metrics_sha256",
            "metrics_bytes",
            "source_sha256",
            "source_bytes",
        },
        expected_peers=peer_count,
    )
    if any(
        row["status_bytes"] <= 0
        or row["metrics_bytes"] <= 0
        or row["source_bytes"]
        != row["status_bytes"] + row["metrics_bytes"] + 16
        for row in telemetry
    ):
        raise RunnerError("leakage telemetry omitted status or runtime metrics")
    return {
        "block_messages": _derive_leakage_block_count(block_path),
        "query_responses": len(queries),
        "event_records": len(events),
        "log_records": len(logs),
        "telemetry_records": len(telemetry),
    }


LEAKAGE_CARRIER_SHAPE_VERSION = 2
LEAKAGE_CARRIER_SHAPE_FIELDS = (
    "version",
    "block_transaction_count",
    "carrier_transaction_ordinal",
    "transaction_encoded_bytes",
    "instruction_encoded_bytes",
    "bundle",
)
LEAKAGE_CARRIER_SHAPE_LEG_FIELDS = (
    "delta_encoded_bytes",
    "nullifier_slots",
    "output_commitment_slots",
    "encrypted_output_encoded_bytes",
    "prepare_encoded_bytes",
    "commit_encoded_bytes",
    "prepare_signers",
    "commit_signers",
)


def validate_leakage_carrier_shape_record(raw: bytes, participants: int) -> dict[str, Any]:
    """Validate one restricted carrier-shape record's exact typed layout and return it.

    Shared with the paired structure check (`private_settlement_leakage_audit`), so a
    stand-alone pair comparison applies exactly this layout to each side.
    """

    label = "carrier shape"
    try:
        text = raw.decode("utf-8")
    except UnicodeError as error:
        raise RunnerError(f"{label} is not UTF-8") from error
    document = exact_fields(
        strict_json_loads(text, label), set(LEAKAGE_CARRIER_SHAPE_FIELDS), label
    )
    if bounded_integer(document["version"], 1, 1_000, f"{label}.version") != (
        LEAKAGE_CARRIER_SHAPE_VERSION
    ):
        raise RunnerError(f"{label} has an unsupported version")
    bound = leakage_audit.DEFAULT_MAX_FILE_BYTES
    transactions = bounded_integer(
        document["block_transaction_count"], 1, MAX_OBSERVATION_COUNT, f"{label}.block_transaction_count"
    )
    # The carrier's position among the block's external entrypoints, which are the
    # transactions of the public block wire in order.
    bounded_integer(
        document["carrier_transaction_ordinal"],
        0,
        transactions - 1,
        f"{label}.carrier_transaction_ordinal",
    )
    bounded_integer(document["transaction_encoded_bytes"], 1, bound, f"{label}.transaction_encoded_bytes")
    instructions = document["instruction_encoded_bytes"]
    if not isinstance(instructions, list) or len(instructions) != 1:
        raise RunnerError(f"{label} must describe exactly the one carrier instruction")
    bounded_integer(instructions[0], 1, bound, f"{label}.instruction_encoded_bytes[0]")
    bundle = exact_fields(
        document["bundle"],
        {"encoded_bytes", "manifest_encoded_bytes", "authority_catalog_encoded_bytes", "legs"},
        f"{label}.bundle",
    )
    for field in ("encoded_bytes", "manifest_encoded_bytes", "authority_catalog_encoded_bytes"):
        bounded_integer(bundle[field], 1, bound, f"{label}.bundle.{field}")
    legs = bundle["legs"]
    if not isinstance(legs, list) or len(legs) != participants:
        raise RunnerError(f"{label} does not describe every participant leg")
    for index, item in enumerate(legs):
        leg_label = f"{label}.bundle.legs[{index}]"
        leg = exact_fields(item, set(LEAKAGE_CARRIER_SHAPE_LEG_FIELDS), leg_label)
        for field in (
            "delta_encoded_bytes",
            "prepare_encoded_bytes",
            "commit_encoded_bytes",
        ):
            bounded_integer(leg[field], 1, bound, f"{leg_label}.{field}")
        for field in ("nullifier_slots", "output_commitment_slots"):
            bounded_integer(leg[field], 0, MAX_OBSERVATION_COUNT, f"{leg_label}.{field}")
        for field in ("prepare_signers", "commit_signers"):
            bounded_integer(leg[field], 1, 4, f"{leg_label}.{field}")
        outputs = leg["encrypted_output_encoded_bytes"]
        if not isinstance(outputs, list) or len(outputs) != leg["output_commitment_slots"]:
            raise RunnerError(f"{leg_label} encrypted outputs do not follow its output slots")
        for position, size in enumerate(outputs):
            bounded_integer(size, 1, bound, f"{leg_label}.encrypted_output_encoded_bytes[{position}]")
    return document


def _validate_leakage_carrier_shape(
    archive: Path, rows: Sequence[Mapping[str, Any]], participants: int
) -> dict[str, Any]:
    """Validate the restricted carrier-shape record (decision 2(i)) and return it."""

    if [row["relative_path"] for row in rows] != ["carrier-shape.json"]:
        raise RunnerError("restricted carrier shape path is non-canonical")
    return validate_leakage_carrier_shape_record(
        _read_restricted_archive_row(archive, rows[0]), participants
    )


def validate_leakage_structure_side(evidence_dir: Path) -> dict[str, Any]:
    """Validate one side's inputs to the paired structure checks; return its carrier record.

    Shared with `private_settlement_leakage_audit.compare_paired_structure`, which reports
    no paired check before both sides pass: the retained archive must replay, hold the one
    canonical carrier-shape record, the one retained carrier block that the public block
    wire equals, and every validator's storage inventory, and each inventory must replay
    against the declared components and the retained storage rows.
    """

    archive = regular_file_under(
        evidence_dir,
        PurePosixPath(SURFACE_FILES["restricted_audit_source"]),
        "restricted leakage source archive",
    )
    groups = _validate_restricted_leakage_source_archive(archive)
    required = {
        "storage_inventory",
        "carrier_shape",
        "block_wire_capture",
        *LEAKAGE_STORAGE_GROUP_KINDS,
    }
    if not required <= set(groups):
        raise RunnerError(
            "restricted leakage source archive lacks a structure source: "
            + ", ".join(sorted(required - set(groups)))
        )
    _validate_retained_block_wire(evidence_dir, groups)
    peer_count = (PRIMARY_PARTICIPANTS + 1) * VALIDATORS_PER_DATASPACE
    carrier = _validate_leakage_carrier_shape(
        archive, groups["carrier_shape"]["rows"], PRIMARY_PARTICIPANTS
    )
    _validate_leakage_storage_inventories(archive, groups, PRIMARY_PARTICIPANTS, peer_count)
    return carrier


def _validate_retained_block_wire(
    evidence_dir: Path, groups: Mapping[str, Mapping[str, Any]]
) -> None:
    """Bind the public block wire to the one canonical retained carrier block row.

    The replayed archive row carries its source length and SHA-256; the public copy must
    equal both, so neither a different retained row nor a stale public copy passes.
    """

    block_path = regular_file_under(
        evidence_dir,
        PurePosixPath(SURFACE_FILES["block_wire_capture"]),
        "leakage block wire",
    )
    block_rows = groups["block_wire_capture"]["rows"]
    block_binding = file_binding(block_path)
    if (
        len(block_rows) != 1
        or block_rows[0]["relative_path"] != "carrier-block-wire.bin"
        or block_rows[0]["source_sha256"] != block_binding["sha256"]
        or block_rows[0]["source_bytes"] != block_binding["bytes"]
    ):
        raise RunnerError("public block-wire artifact differs from its retained raw source")


def _validate_retained_nonpacket_source_rows(
    evidence_dir: Path,
    archive: Path,
    groups: Mapping[str, Mapping[str, Any]],
) -> None:
    """Bind every public source-digest row to exact retained source bytes."""

    peer_count = (PRIMARY_PARTICIPANTS + 1) * VALIDATORS_PER_DATASPACE
    _validate_retained_block_wire(evidence_dir, groups)
    specifications = {
        "event_capture": (
            "leakage events",
            {
                "peer_index",
                "source_sha256",
                "source_bytes",
            },
            None,
        ),
        "query_capture": (
            "leakage queries",
            {
                "peer_index",
                "source_sha256",
                "source_bytes",
            },
            peer_count,
        ),
        "telemetry_capture": (
            "leakage telemetry",
            {
                "peer_index",
                "status_sha256",
                "status_bytes",
                "metrics_sha256",
                "metrics_bytes",
                "source_sha256",
                "source_bytes",
            },
            peer_count,
        ),
        "operator_log": (
            "leakage operator logs",
            {
                "peer_index",
                "stdout_sha256",
                "stderr_sha256",
                "stdout_bytes",
                "stderr_bytes",
            },
            peer_count,
        ),
    }
    for surface, (label, fields, expected_peers) in specifications.items():
        records = _leakage_json_records(
            regular_file_under(
                evidence_dir, PurePosixPath(SURFACE_FILES[surface]), label
            ),
            label=label,
            fields=fields,
            expected_peers=expected_peers,
        )
        source_rows = groups[surface]["rows"]
        if len(records) != len(source_rows):
            raise RunnerError(f"{surface} records omit retained raw sources")
        for index, (record, source_row) in enumerate(zip(records, source_rows)):
            source = _read_restricted_archive_row(archive, source_row)
            if surface in {"event_capture", "query_capture"}:
                if (
                    record["source_bytes"] != len(source)
                    or record["source_sha256"] != hashlib.sha256(source).hexdigest()
                ):
                    raise RunnerError(f"{surface}[{index}] has a false source binding")
            elif surface == "telemetry_capture":
                if len(source) < 16:
                    raise RunnerError("telemetry retained source is truncated")
                status_bytes = struct.unpack_from("<Q", source, 0)[0]
                metrics_offset = 8 + status_bytes
                if metrics_offset + 8 > len(source):
                    raise RunnerError("telemetry retained status length is invalid")
                metrics_bytes = struct.unpack_from("<Q", source, metrics_offset)[0]
                status = source[8:metrics_offset]
                metrics = source[metrics_offset + 8 :]
                if (
                    metrics_bytes != len(metrics)
                    or record["status_bytes"] != len(status)
                    or record["metrics_bytes"] != len(metrics)
                    or record["source_bytes"] != len(source)
                    or record["status_sha256"] != hashlib.sha256(status).hexdigest()
                    or record["metrics_sha256"] != hashlib.sha256(metrics).hexdigest()
                    or record["source_sha256"] != hashlib.sha256(source).hexdigest()
                ):
                    raise RunnerError(f"telemetry_capture[{index}] has a false source binding")
            else:
                if len(source) < 16:
                    raise RunnerError("operator retained source is truncated")
                stdout_bytes = struct.unpack_from("<Q", source, 0)[0]
                stderr_offset = 8 + stdout_bytes
                if stderr_offset + 8 > len(source):
                    raise RunnerError("operator retained stdout length is invalid")
                stderr_bytes = struct.unpack_from("<Q", source, stderr_offset)[0]
                stdout = source[8:stderr_offset]
                stderr = source[stderr_offset + 8 :]
                if (
                    stderr_bytes != len(stderr)
                    or record["stdout_bytes"] != len(stdout)
                    or record["stderr_bytes"] != len(stderr)
                    or record["stdout_sha256"] != hashlib.sha256(stdout).hexdigest()
                    or record["stderr_sha256"] != hashlib.sha256(stderr).hexdigest()
                ):
                    raise RunnerError(f"operator_log[{index}] has a false source binding")


def validate_leakage_response(
    response: Mapping[str, Any],
    *,
    plan: Mapping[str, Any],
    job: Mapping[str, Any],
    evidence_dir: Path,
) -> tuple[
    dict[str, int], list[tuple[str, Path, dict[str, Any]]]
]:
    """Validate one secret-only differential capture and its file inventory."""

    common = validate_common_response(response, plan=plan, job=job)
    payload = exact_fields(
        common["payload"],
        LEAKAGE_PAYLOAD_FIELDS,
        "leakage payload",
    )
    if payload["variant"] != job["variant"]:
        raise RunnerError("leakage response changed the requested variant")
    if payload["canaries_injected"] != job["canary_names"]:
        raise RunnerError("leakage harness did not inject every requested canary")
    if payload["canary_commitments"] != job["canary_commitments"]:
        raise RunnerError("leakage harness canary commitments do not match the request")
    for field in (
        "only_secret_fields_changed",
        "capture_complete",
        "finalized_receipt_observed",
        "each_leg_applied_exactly_once",
    ):
        require_true(payload[field], f"leakage.{field}")
    if payload["successful_leg_applications"] != PRIMARY_PARTICIPANTS:
        raise RunnerError("leakage run did not apply every primary leg")
    bounded_integer(
        payload["continuous_atomicity_checks"],
        (PRIMARY_PARTICIPANTS + 1) * VALIDATORS_PER_DATASPACE * 3,
        MAX_OBSERVATION_COUNT,
        "leakage.continuous_atomicity_checks",
    )
    bounded_integer(
        payload["partial_visible_observations"],
        0,
        0,
        "leakage.partial_visible_observations",
    )
    bounded_integer(
        payload["partial_spendable_observations"],
        0,
        0,
        "leakage.partial_spendable_observations",
    )
    counts = payload["traffic_counts"]
    if not isinstance(counts, dict) or set(counts) != set(
        leakage_audit.REQUIRED_COUNT_CHANNELS
    ):
        raise RunnerError("leakage traffic-count inventory is incomplete")
    normalized_counts = {
        channel: bounded_integer(
            counts[channel],
            1,
            MAX_OBSERVATION_COUNT,
            f"leakage.counts.{channel}",
        )
        for channel in leakage_audit.REQUIRED_COUNT_CHANNELS
    }
    provenance = exact_fields(
        payload["capture_provenance"],
        {"raw_pcap", "port_manifest", "ports", "packet_counts", "tcpdump"},
        "leakage.capture_provenance",
    )
    raw_pcap_binding = exact_fields(
        provenance["raw_pcap"], {"sha256", "bytes"}, "leakage.raw_pcap"
    )
    manifest_binding = exact_fields(
        provenance["port_manifest"],
        {"sha256", "bytes"},
        "leakage.port_manifest",
    )
    for label, binding in (
        ("raw_pcap", raw_pcap_binding),
        ("port_manifest", manifest_binding),
    ):
        if (
            not isinstance(binding["sha256"], str)
            or SHA256.fullmatch(binding["sha256"]) is None
            or binding["sha256"] == "0" * 64
        ):
            raise RunnerError(f"leakage {label} digest is invalid")
        bounded_integer(
            binding["bytes"], 1, leakage_audit.DEFAULT_MAX_FILE_BYTES, f"leakage.{label}.bytes"
        )
    try:
        port_document = exact_fields(
            provenance["ports"],
            capture_split.PORT_MANIFEST_FIELDS,
            "leakage.capture_provenance.ports",
        )
        groups = capture_split.validate_port_manifest(port_document)
    except (RunnerError, capture_split.CaptureSplitError) as error:
        raise RunnerError(f"leakage capture port binding is invalid: {error}") from error
    peer_count = (PRIMARY_PARTICIPANTS + 1) * VALIDATORS_PER_DATASPACE
    participant_visibilities = canonical_participant_visibilities(PRIMARY_PARTICIPANTS)
    expected_public_p2p = (
        1 + participant_visibilities.count(PUBLIC_PARTICIPANT_VISIBILITY)
    ) * VALIDATORS_PER_DATASPACE
    expected_restricted_p2p = participant_visibilities.count(
        RESTRICTED_PARTICIPANT_VISIBILITY
    ) * VALIDATORS_PER_DATASPACE
    if (
        len(groups["torii"]) != peer_count
        or len(groups["public_p2p"]) != expected_public_p2p
        or len(groups["restricted_p2p"]) != expected_restricted_p2p
    ):
        raise RunnerError("leakage capture ports do not cover the exact N=3 topology")
    if capture_split.canonical_port_manifest_binding(groups) != manifest_binding:
        raise RunnerError("leakage port-manifest binding is not derived from its port document")
    tcpdump = exact_fields(
        provenance["tcpdump"],
        {"stderr_base64", "stderr_sha256", "stderr_bytes", "statistics"},
        "leakage.capture_provenance.tcpdump",
    )
    try:
        tcpdump_stderr = base64.b64decode(tcpdump["stderr_base64"], validate=True)
    except (TypeError, ValueError) as error:
        raise RunnerError("leakage tcpdump stderr is not canonical base64") from error
    if (
        not tcpdump_stderr
        or base64.b64encode(tcpdump_stderr).decode("ascii")
        != tcpdump["stderr_base64"]
        or hashlib.sha256(tcpdump_stderr).hexdigest() != tcpdump["stderr_sha256"]
        or len(tcpdump_stderr) != tcpdump["stderr_bytes"]
    ):
        raise RunnerError("leakage tcpdump stderr binding is false")
    try:
        replayed_tcpdump_statistics = capture_split.parse_tcpdump_statistics(
            tcpdump_stderr
        )
    except capture_split.CaptureSplitError as error:
        raise RunnerError(f"leakage tcpdump statistics are invalid: {error}") from error
    if replayed_tcpdump_statistics != tcpdump["statistics"]:
        raise RunnerError("leakage tcpdump statistics differ from retained stderr")
    split_counts = exact_fields(
        provenance["packet_counts"],
        set(capture_split.PACKET_COUNT_FIELDS),
        "leakage.capture_provenance.packet_counts",
    )
    normalized_split_counts = {
        channel: bounded_integer(
            split_counts[channel],
            1,
            MAX_OBSERVATION_COUNT,
            f"leakage.packet_counts.{channel}",
        )
        for channel in split_counts
    }
    artifacts = payload["artifacts"]
    expected_surfaces = sorted(SURFACE_FILES)
    if not isinstance(artifacts, list) or len(artifacts) != len(expected_surfaces):
        raise RunnerError("leakage artifacts must cover every required surface")
    if evidence_dir.is_symlink() or not evidence_dir.is_dir():
        raise RunnerError("leakage evidence root must be a regular directory")
    by_surface: dict[str, tuple[Path, dict[str, Any]]] = {}
    source_claims: dict[str, dict[str, Any]] = {}
    derivative_rows: dict[str, list[dict[str, Any]]] = {}
    total_bytes = 0
    for index, item in enumerate(artifacts):
        row = exact_fields(
            item,
            LEAKAGE_ARTIFACT_FIELDS,
            f"leakage.artifacts[{index}]",
        )
        surface = row["surface"]
        if surface != expected_surfaces[index]:
            raise RunnerError(
                "leakage surfaces must be complete and canonically ordered"
            )
        relative = safe_relative_path(
            row["relative_name"], f"leakage.artifacts[{index}].relative_name"
        )
        if relative.as_posix() != SURFACE_FILES[surface]:
            raise RunnerError(
                f"leakage surface {surface} used a non-canonical filename"
            )
        source = regular_file_under(
            evidence_dir, relative, f"leakage surface {surface}"
        )
        binding = file_binding(source)
        if binding["bytes"] == 0:
            raise RunnerError(f"leakage surface {surface} must not be empty")
        if binding["bytes"] > leakage_audit.DEFAULT_MAX_FILE_BYTES:
            raise RunnerError(f"leakage surface {surface} exceeds the file-size bound")
        total_bytes += binding["bytes"]
        if total_bytes > leakage_audit.DEFAULT_MAX_TOTAL_BYTES:
            raise RunnerError("leakage capture exceeds the total-size bound")
        if binding != {"sha256": row["sha256"], "bytes": row["bytes"]}:
            raise RunnerError(f"leakage surface {surface} binding is false")
        if (
            not isinstance(row["source_sha256"], str)
            or SHA256.fullmatch(row["source_sha256"]) is None
            or row["source_sha256"] == "0" * 64
        ):
            raise RunnerError(f"leakage surface {surface} has an invalid source digest")
        bounded_integer(
            row["source_bytes"],
            1,
            leakage_audit.DEFAULT_MAX_TOTAL_BYTES,
            f"leakage.artifacts[{index}].source_bytes",
        )
        bounded_integer(
            row["source_count"],
            1,
            MAX_OBSERVATION_COUNT,
            f"leakage.artifacts[{index}].source_count",
        )
        if row["relative_name"].endswith(".pcapng") and (
            row["source_sha256"] != raw_pcap_binding["sha256"]
            or row["source_bytes"] != raw_pcap_binding["bytes"]
            or row["source_count"] != 1
        ):
            raise RunnerError(f"leakage packet surface {surface} is not bound to the raw pcap")
        if surface == "restricted_packet_source" and (
            binding != raw_pcap_binding
            or row["source_sha256"] != raw_pcap_binding["sha256"]
            or row["source_bytes"] != raw_pcap_binding["bytes"]
            or row["source_count"] != 1
        ):
            raise RunnerError("retained raw packet capture has a false provenance binding")
        derivative_kind = LEAKAGE_STORAGE_GROUP_KINDS.get(surface)
        if derivative_kind is not None:
            source_count, source_bytes, rows = _validate_leakage_digest_derivative(
                source, derivative_kind
            )
            if (
                source_count != row["source_count"]
                or source_bytes != row["source_bytes"]
            ):
                raise RunnerError(
                    f"leakage surface {surface} source provenance differs from its digest frame"
                )
            derivative_rows[surface] = rows
        source_claims[surface] = {
            "source_sha256": row["source_sha256"],
            "source_bytes": row["source_bytes"],
            "source_count": row["source_count"],
        }
        by_surface[surface] = (source, binding)
    if set(by_surface) != set(SURFACE_FILES):
        raise RunnerError("leakage capture does not contain every required surface")
    restricted_source = by_surface["restricted_audit_source"][0]
    restricted_groups = _validate_restricted_leakage_source_archive(restricted_source)
    required_restricted_groups = {
        "block_wire_capture",
        "event_capture",
        "kura_artifact",
        "merge_artifact",
        "operator_log",
        "query_capture",
        "snapshot_artifact",
        "telemetry_capture",
        "coordinator_log",
        "storage_inventory",
        "atomicity_observation",
        "carrier_shape",
    }
    if set(restricted_groups) != required_restricted_groups:
        raise RunnerError("restricted leakage source archive has an incomplete source inventory")
    expected_indexed_paths = {
        "query_capture": [f"peer-{index:03}.norito" for index in range(peer_count)],
        "telemetry_capture": [
            f"peer-{index:03}.status-metrics" for index in range(peer_count)
        ],
        "operator_log": [
            f"validator-{index:03}.stdout-stderr" for index in range(peer_count)
        ],
        "atomicity_observation": [
            f"peer-{index:03}.json" for index in range(peer_count)
        ],
    }
    for surface, expected_paths in expected_indexed_paths.items():
        if [row["relative_path"] for row in restricted_groups[surface]["rows"]] != expected_paths:
            raise RunnerError(f"restricted {surface} paths do not cover every validator")
    if [row["relative_path"] for row in restricted_groups["event_capture"]["rows"]] != [
        "event-000.norito"
    ]:
        raise RunnerError("restricted event source path is non-canonical")
    if [row["relative_path"] for row in restricted_groups["coordinator_log"]["rows"]] != [
        "coordinator-000/stdout-stderr.log"
    ]:
        raise RunnerError("restricted coordinator log path is non-canonical")
    replayed_atomicity_checks = _validate_leakage_atomicity_observations(
        restricted_source,
        restricted_groups["atomicity_observation"]["rows"],
        PRIMARY_PARTICIPANTS,
        peer_count,
    )
    if replayed_atomicity_checks != payload["continuous_atomicity_checks"]:
        raise RunnerError("atomicity check count is not backed by retained observations")
    _validate_leakage_storage_inventories(
        restricted_source,
        restricted_groups,
        PRIMARY_PARTICIPANTS,
        peer_count,
    )
    _validate_leakage_carrier_shape(
        restricted_source,
        restricted_groups["carrier_shape"]["rows"],
        PRIMARY_PARTICIPANTS,
    )
    _validate_retained_nonpacket_source_rows(
        evidence_dir, restricted_source, restricted_groups
    )
    for surface in required_restricted_groups.intersection(source_claims):
        claim = source_claims[surface]
        group = restricted_groups[surface]
        if claim != {
            "source_sha256": group["source_sha256"],
            "source_bytes": group["source_bytes"],
            "source_count": group["source_count"],
        }:
            raise RunnerError(
                f"leakage surface {surface} is not bound to its retained raw sources"
            )
    if source_claims["restricted_audit_source"] != _single_file_source_binding(
        restricted_source
    ):
        raise RunnerError("restricted leakage source artifact has a false self-binding")
    for surface, rows in derivative_rows.items():
        raw_rows = restricted_groups[surface]["rows"]
        expected_rows = [
            {
                "component": _leakage_storage_archive_component(
                    row["relative_path"], surface
                ),
                "path_sha256": hashlib.sha256(
                    row["relative_path"].encode("utf-8")
                ).hexdigest(),
                "source_bytes": row["source_bytes"],
                "source_sha256": row["source_sha256"],
            }
            for row in raw_rows
        ]
        if rows != expected_rows:
            raise RunnerError(
                f"leakage derivative {surface} does not describe its retained raw sources"
            )
    declared_names = {SURFACE_FILES[surface] for surface in SURFACE_FILES}
    try:
        actual_entries = list(evidence_dir.iterdir())
    except OSError as error:
        raise RunnerError(f"cannot enumerate leakage evidence: {error}") from error
    if (
        {entry.name for entry in actual_entries} != declared_names
        or any(entry.is_symlink() or not entry.is_file() for entry in actual_entries)
    ):
        raise RunnerError("leakage evidence directory contains an undeclared file")
    try:
        replayed_split_counts = capture_split.derive_split_packet_counts(
            evidence_dir, groups
        )
        raw_capture = by_surface["restricted_packet_source"][0]
        with tempfile.TemporaryDirectory(prefix="aps-capture-replay-") as temporary:
            replay_root = Path(temporary)
            raw_replayed_counts = capture_split.packet_count_claims(
                capture_split.split_capture(
                    raw_capture,
                    replay_root,
                    groups,
                    expected_source_packets=replayed_tcpdump_statistics[
                        "captured_packets"
                    ],
                )
            )
            replayed_bindings = {
                name: file_binding(replay_root / relative)
                for name, relative in capture_split.OUTPUT_NAMES.items()
            }
        retained_bindings = {
            name: by_surface[
                {
                    "sanitized": "sanitized_capture",
                    "torii": "torii_capture",
                    "public_p2p": "public_p2p_capture",
                    "restricted_p2p": "restricted_p2p_capture",
                }[name]
            ][1]
            for name in capture_split.OUTPUT_NAMES
        }
    except (
        capture_split.CaptureSplitError,
        capture_split.pcapng.CaptureFormatError,
        OSError,
    ) as error:
        raise RunnerError(f"leakage split captures cannot be replayed: {error}") from error
    if raw_replayed_counts != replayed_split_counts:
        raise RunnerError("retained raw pcap produces different packet-count claims")
    if replayed_bindings != retained_bindings:
        raise RunnerError("retained split captures are not exact derivatives of the raw pcap")
    if replayed_split_counts != normalized_split_counts:
        raise RunnerError("leakage split-count claims differ from the final packet files")
    nonpacket_counts = derive_leakage_nonpacket_counts(evidence_dir)
    source_backed_counts = {
        "torii_request_packets": replayed_split_counts["torii_request_packets"],
        "torii_response_packets": replayed_split_counts["torii_response_packets"],
        "public_p2p_packets": replayed_split_counts["public_p2p_packets"],
        "restricted_p2p_packets": replayed_split_counts["restricted_p2p_packets"],
        **nonpacket_counts,
    }
    if normalized_counts != source_backed_counts:
        raise RunnerError("leakage traffic-count claims are not source-backed")
    return normalized_counts, [
        (surface, by_surface[surface][0], by_surface[surface][1])
        for surface in expected_surfaces
    ]


def prepare_benchmark_session(
    plan: Mapping[str, Any], plan_root: Path, campaign_root: Path,
    campaign_identity: Mapping[str, str], descriptor: Mapping[str, Any],
) -> dict[str, Any]:
    """Prebind every exact request; create no durable attempt start or process."""
    matches = [row for row in plan["benchmark_sessions"] if row["session_id"] == descriptor["session_id"]]
    if len(matches) != 1 or canonical_bytes(matches[0]) != canonical_bytes(descriptor):
        raise RunnerError("session descriptor is absent, repeated or substituted")
    session_id = session_control.digest(descriptor["session_id"])
    indexed = [(ordinal, job) for ordinal, job in enumerate(plan["jobs"], 1)
               if job.get("session_id") == session_id]
    expected_count = descriptor["warmup_attempts"] + descriptor["measured_attempts"]
    if (len(indexed) != expected_count or expected_count < 6
            or [ordinal for ordinal, _ in indexed] != list(range(indexed[0][0], indexed[0][0] + expected_count))):
        raise RunnerError("session attempts are incomplete or interrupted in the full plan")
    for index, (_, job) in enumerate(indexed):
        if (job.get("kind") != "benchmark" or job.get("session_attempt_index") != index
                or type(job.get("warmup")) is not bool
                or job["warmup"] != (index < descriptor["warmup_attempts"])
                or any(job[key] != descriptor[key] for key in (
                    "profile", "participants", "seed", "configuration_sha256", "workload_manifest_sha256"))):
            raise RunnerError("session job differs from its canonical descriptor")
    session_directory = campaign_root / "sessions" / session_id
    fresh_private_directory(session_directory)
    fresh_private_directory(session_directory / "control")
    session_nonce = os.urandom(32).hex()
    rows = []
    with session_control.RecordDirectory(campaign_root) as records:
        for index, (ordinal, job) in enumerate(indexed):
            attempt_id = attempt_accounting.registered_attempt_id(
                campaign_identity["scope_sha256"], campaign_identity["campaign_id"],
                campaign_identity["plan_sha256"], job["request_id"],
            )
            execution_job = {**job, "invocation_nonce": os.urandom(32).hex(),
                             "session_invocation_nonce": session_nonce, "attempt_id": attempt_id}
            request = build_request(plan, plan_root, execution_job)
            output_directory = f"attempts/{ordinal:05}-{job['request_id']}"
            fresh_private_directory(campaign_root / output_directory)
            fresh_private_directory(campaign_root / output_directory / "evidence")
            fresh_private_directory(campaign_root / output_directory / "evidence" / "benchmark-protocol")
            request_reference = records.publish(
                f"{output_directory}/request.json", session_control.canonical(request),
            )
            rows.append({
                "attempt_id": attempt_id, "request_id": job["request_id"],
                "invocation_nonce": execution_job["invocation_nonce"], "session_attempt_index": index,
                "request": request_reference, "output_directory": output_directory,
            })
        session_request = {
            "version": VERSION, "protocol": PROTOCOL, "kind": "benchmark_session",
            **campaign_identity, "session_id": session_id, "session_invocation_nonce": session_nonce,
            "workload_manifest_sha256": descriptor["workload_manifest_sha256"],
            "workload_manifest": attempt_accounting.build_benchmark_workload_policy(descriptor["participants"]),
            "commit": plan["commit"], "configuration_sha256": descriptor["configuration_sha256"],
            "profile": descriptor["profile"], "participants": descriptor["participants"],
            "seed": descriptor["seed"], "warmups": descriptor["warmup_attempts"], "attempts": rows,
        }
        reference = records.publish(f"sessions/{session_id}/request.json", session_control.canonical(session_request))
    return {"request": session_request, "reference": reference,
            "identity": {"version": VERSION, "protocol": PROTOCOL, **campaign_identity,
                         "session_id": session_id, "session_invocation_nonce": session_nonce,
                         "session_request_sha256": reference["sha256"]}}


def publish_benchmark_session_start(
    prepared: Mapping[str, Any], *, records: session_control.RecordDirectory,
    command: Sequence[str], harness: Mapping[str, Any],
) -> dict[str, Any]:
    """Bind the exact owner command before starting warmup zero or spawning."""
    identity = session_control.identity(prepared["identity"])
    if (type(command) not in (list, tuple) or not command
            or any(type(part) is not str or not part or "\x00" in part for part in command)):
        raise RunnerError("session owner command is malformed")
    session_control.reference({"path": "harness", **harness})
    if records.read(prepared["reference"]) != session_control.canonical(prepared["request"]):
        raise RunnerError("prepared session request changed before owner start")
    value = {**identity, "request": prepared["reference"], "command": list(command),
             "harness": dict(harness), "started_ns": time.time_ns()}
    return records.publish(f"sessions/{identity['session_id']}/started.json", session_control.canonical(value))


def publish_benchmark_attempt_start(
    prepared: Mapping[str, Any], index: int, *, records: session_control.RecordDirectory,
    session_started: Mapping[str, Any], ordinal: int, outer_timeout_ms: int,
    preceding_acceptance: Mapping[str, Any] | None,
) -> dict[str, Any]:
    """Create the only attempted boundary after validating its predecessor ACK."""
    identity = session_control.identity(prepared["identity"])
    session_control.unsigned(index)
    session_control.unsigned(ordinal)
    session_control.unsigned(outer_timeout_ms)
    if ordinal < 1 or outer_timeout_ms < 1 or index >= len(prepared["request"]["attempts"]):
        raise RunnerError("attempt start has an invalid ordinal, budget or session index")
    if records.read(prepared["reference"]) != session_control.canonical(prepared["request"]):
        raise RunnerError("prepared session request changed before attempt start")
    started = session_control.decode(records.read(dict(session_started)))
    if (any(started.get(key) != value for key, value in identity.items())
            or started.get("request") != prepared["reference"]):
        raise RunnerError("attempt start does not bind its actual session start")
    row = prepared["request"]["attempts"][index]
    if row["output_directory"] != f"attempts/{ordinal:05}-{row['request_id']}":
        raise RunnerError("attempt start uses a different full-plan ordinal")
    if index == 0:
        if preceding_acceptance is not None:
            raise RunnerError("first attempt has no predecessor acknowledgement")
    else:
        if preceding_acceptance is None:
            raise RunnerError("successor attempt requires a durable acceptance")
        binding = dict(preceding_acceptance)
        wire = session_control.RetainedMessage(records.read(binding), binding)
        acceptance = session_control.validate_message(wire.decoded())
        previous = prepared["request"]["attempts"][index - 1]
        if (acceptance["kind"] != "accept" or acceptance["channel"] != "runner_adapter"
                or any(acceptance[key] != value for key, value in identity.items())
                or any(acceptance["payload"][key] != previous[key] for key in session_control.ATTEMPT_FIELDS)):
            raise RunnerError("successor start substitutes its preceding acceptance")
        # ACK semantic validation and ordered chain replay remain owned by the
        # live session controller and the canonical evidence reducer.
    request = session_control.decode(records.read(row["request"]))
    if (request["request_id"] != row["request_id"] or request["invocation_nonce"] != row["invocation_nonce"]
            or request["session_attempt_index"] != index
            or request["session_id"] != identity["session_id"]
            or request["session_invocation_nonce"] != identity["session_invocation_nonce"]):
        raise RunnerError("attempt request changed before its durable start")
    value = {**identity, **{key: row[key] for key in session_control.ATTEMPT_FIELDS},
             "ordinal": ordinal, "session_started": dict(session_started), "request": row["request"],
             "outer_timeout_ms": outer_timeout_ms, "started_ns": time.time_ns(),
             "preceding_acceptance": None if preceding_acceptance is None else dict(preceding_acceptance)}
    return records.publish(f"{row['output_directory']}/started.json", session_control.canonical(value))


def build_request(
    plan: Mapping[str, Any],
    plan_root: Path,
    job: Mapping[str, Any],
) -> dict[str, Any]:
    """Build one exact harness request, including secret canaries only when needed."""

    configuration_manifest_path = regular_file_under(
        plan_root,
        safe_relative_path(
            plan["configuration_manifest"]["path"],
            "plan.configuration_manifest.path",
        ),
        "plan.configuration_manifest",
    )
    configuration_manifest = read_bound_json_file(
        configuration_manifest_path,
        {
            "sha256": plan["configuration_manifest"]["sha256"],
            "bytes": plan["configuration_manifest"]["bytes"],
        },
        "configuration manifest",
    )
    matching_configurations = [
        row
        for row in configuration_manifest["configurations"]
        if row["participants"] == job["participants"]
    ]
    if len(matching_configurations) != 1:
        raise RunnerError("request cannot resolve one participant configuration")
    configuration_reference = matching_configurations[0]
    configuration_path = regular_file_under(
        plan_root,
        safe_relative_path(
            configuration_reference["path"], "configuration.path"
        ),
        "request configuration",
    )
    configuration = read_bound_json_file(
        configuration_path,
        {
            "sha256": job["configuration_sha256"],
            "bytes": configuration_reference["bytes"],
        },
        "request configuration",
    )
    participant_visibilities = canonical_participant_visibilities(
        job["participants"]
    )
    if (
        not isinstance(configuration, dict)
        or configuration.get("participant_visibilities") != participant_visibilities
    ):
        raise RunnerError(
            "request configuration does not bind the canonical participant "
            "visibility profile"
        )
    invocation_nonce = job.get("invocation_nonce")
    if (
        not isinstance(invocation_nonce, str)
        or SHA256.fullmatch(invocation_nonce) is None
        or invocation_nonce == "0" * 64
    ):
        raise RunnerError("request requires a random 256-bit invocation nonce")
    request: dict[str, Any] = {
        "version": VERSION,
        "protocol": PROTOCOL,
        "request_id": job["request_id"],
        "invocation_nonce": invocation_nonce,
        "kind": job["kind"],
        "commit": plan["commit"],
        "hardware_sha256": plan["hardware"]["sha256"],
        "hardware_profile_sha256": plan["hardware"]["profile_sha256"],
        "configuration_sha256": job["configuration_sha256"],
        "participants": job["participants"],
        "participant_visibilities": participant_visibilities,
        "validators_per_dataspace": VALIDATORS_PER_DATASPACE,
        "global_validators": GLOBAL_VALIDATORS,
        "quorum": QUORUM,
        "mandatory_signed_rs16_da_rbc": True,
        "minimum_signed_rs16_da_observations": (
            minimum_signed_rs16_da_observations(job["participants"])
        ),
        "authenticated_private_settlement_route_control": True,
        "seed": job["seed"],
        "configuration": configuration,
    }
    if job["kind"] != "benchmark":
        request["run"] = job["run"]
    else:
        for key in ("session_id", "session_invocation_nonce", "workload_manifest_sha256"):
            session_control.digest(job.get(key))
        session_control.unsigned(job.get("session_attempt_index"))
        expected_policy = object_digest(attempt_accounting.build_benchmark_workload_policy(job["participants"]))
        if job["workload_manifest_sha256"] != expected_policy:
            raise RunnerError("benchmark request changes its registered economic policy")
        request.update({key: job[key] for key in (
            "session_id", "session_invocation_nonce", "session_attempt_index", "workload_manifest_sha256",
        )})
    if job["kind"] == "fault":
        request["payload"] = {
            "loss_phases": list(fault_report.REQUIRED_LOSS_PHASES),
            "loss_percentages": list(fault_report.REQUIRED_LOSS_PERCENTAGES),
            "phase_cuts": list(fault_report.REQUIRED_PHASE_CUTS),
            "crash_boundaries": list(fault_report.REQUIRED_CRASH_BOUNDARIES),
            "committee_validator_restarts": list(range(job["participants"])),
            "restart_coordinator": True,
            "restart_global_node": True,
            "maximum_simultaneously_unavailable_per_committee": 1,
            "continuous_atomicity_checks": True,
            "prepare_qc_normalization": {
                "first_signer_subset": [0, 1, 2],
                "second_signer_subset": [0, 1, 3],
                "accept_equivalent_subsets_only_for_identical_body": True,
                "bind_authority_indices": True,
                "bind_every_signed_body": True,
                "reject_changed_certified_body": True,
            },
        }
    elif job["kind"] == "benchmark":
        request["payload"] = {
            "profile": job["profile"],
            "warmup": job["warmup"],
            "stages": list(
                benchmark_report.REQUIRED_PRIVATE_STAGES
                if job["profile"] == "private"
                else ("global_finality", "end_to_end")
            ),
            # CPU/RSS/network belong to the retained adapter window.
            "resources": ["proof_bytes", "receipt_bytes", "storage_growth_bytes"],
        }
    else:
        canary_path = regular_file_under(
            plan_root,
            safe_relative_path(
                plan["canary_manifest"]["path"], "plan.canary_manifest.path"
            ),
            "plan.canary_manifest",
        )
        manifest = read_bound_json_file(
            canary_path,
            {
                "sha256": plan["canary_manifest"]["sha256"],
                "bytes": plan["canary_manifest"]["bytes"],
            },
            "canary manifest",
        )
        selected_canaries = canaries_for_variant(manifest, job["variant"])
        selected_commitments = {
            entry["name"]: object_digest(entry) for entry in selected_canaries
        }
        if (
            [entry["name"] for entry in selected_canaries]
            != job["canary_names"]
            or selected_commitments != job["canary_commitments"]
        ):
            raise RunnerError("request canaries differ from the frozen job binding")
        request["payload"] = {
            "variant": job["variant"],
            "canaries": selected_canaries,
            "canary_commitments": job["canary_commitments"],
            "only_secret_fields_change": True,
            "capture_surfaces": [
                {"surface": surface, "relative_name": SURFACE_FILES[surface]}
                for surface in sorted(SURFACE_FILES)
            ],
            "traffic_count_channels": list(
                leakage_audit.REQUIRED_COUNT_CHANNELS
            ),
        }
    return request


def _process_group_exists(process_group: int) -> bool:
    """Return whether the exact harness-owned POSIX process group still exists."""

    try:
        os.killpg(process_group, 0)
    except ProcessLookupError:
        return False
    except PermissionError as error:
        raise RunnerError("cannot inspect the harness-owned process group") from error
    return True


def private_record(path: Path, value: Any) -> None:
    """Durably create one immutable owner-only attempt/outcome JSON record."""

    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    try:
        with os.fdopen(descriptor, "wb", closefd=False) as stream:
            stream.write(canonical_bytes(value) + b"\n")
            stream.flush()
            os.fsync(descriptor)
    finally:
        os.close(descriptor)
    directory = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)


def publish_campaign_fragment(path: Path, value: Any) -> None:
    """Publish fully synced bytes atomically, retaining the pending record on error.

    The success name is never used for an incomplete write. A hard link gives
    an atomic no-overwrite publication, while the pending name preserves the
    exact bytes if syncing the new directory entry fails. Such a failure
    removes the success name before it propagates to the campaign failure log.
    """

    pending = path.with_name(f"{path.stem}.pending{path.suffix}")
    private_record(pending, value)
    linked = False
    try:
        os.link(pending, path, follow_symlinks=False)
        linked = True
        directory = os.open(path.parent, os.O_RDONLY)
        try:
            os.fsync(directory)
        finally:
            os.close(directory)
    except BaseException:
        if linked:
            path.unlink()
            directory = os.open(path.parent, os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
        raise


def fresh_private_directory(path: Path) -> None:
    """Create a new canonical owner-only directory without adopting prior evidence."""

    if not path.is_absolute() or path.resolve(strict=False) != path:
        raise RunnerError("attempt/output directory must be absolute and canonical")
    path.mkdir(mode=0o700)
    path.chmod(0o700)


def retained_file_inventory(root: Path) -> list[dict[str, Any]]:
    """Record regular raw files without following unexpected harness-created symlinks."""

    inventory = []
    for directory, subdirectories, files in os.walk(root, followlinks=False):
        directory_path = Path(directory)
        for name in sorted(subdirectories + files):
            path = directory_path / name
            relative = path.relative_to(root).as_posix()
            try:
                info = path.lstat()
                if stat.S_ISLNK(info.st_mode):
                    inventory.append({"path": relative, "kind": "symlink", "target": os.readlink(path)})
                elif stat.S_ISREG(info.st_mode):
                    inventory.append({"path": relative, "kind": "file", **file_binding(path)})
                elif not stat.S_ISDIR(info.st_mode):
                    inventory.append({"path": relative, "kind": "nonregular", "mode": stat.S_IMODE(info.st_mode)})
            except (OSError, RunnerError) as error:
                # An unreadable/unstable failed artifact must not erase the other
                # files or replace the original failure with an inventory error.
                inventory.append({"path": relative, "kind": "unreadable", "error": str(error)})
    return sorted(inventory, key=lambda item: item["path"])




def invoke_harness(
    harness: Path,
    request: Mapping[str, Any],
    *,
    attempt_dir: Path,
    timeout_seconds: int,
    expected_harness_binding: Mapping[str, Any] | None = None,
    accounting_identity: Mapping[str, Any] | None = None,
) -> tuple[dict[str, Any], Path, Path, dict[str, Any]]:
    """Run one harness in a permanent fresh attempt directory, retaining failures.

    Request, stdout, stderr, raw response and evidence remain on disk even when
    process execution or response validation fails. The caller owns semantic
    validation and its separate immutable validation outcome. No temporary
    owner or automatic cleanup is returned; retries require a new campaign.
    """

    if timeout_seconds <= 0:
        raise RunnerError("harness timeout must be positive")
    if request.get("kind") == "benchmark":
        raise RunnerError("benchmarks require the retained session execution owner")
    identity = {} if accounting_identity is None else dict(accounting_identity)
    if identity:
        exact_fields(identity, {"scope_sha256", "campaign_id", "plan_sha256", "attempt_id"}, "attempt identity")
        for field in ("scope_sha256", "plan_sha256", "attempt_id"):
            if not isinstance(identity[field], str) or SHA256.fullmatch(identity[field]) is None:
                raise RunnerError("attempt accounting digest is malformed")
        if not isinstance(identity["campaign_id"], str) or re.fullmatch(r"[a-z0-9][a-z0-9_-]{0,63}", identity["campaign_id"]) is None:
            raise RunnerError("attempt campaign id is malformed")
        expected_attempt_id = attempt_accounting.registered_attempt_id(
            identity["scope_sha256"], identity["campaign_id"], identity["plan_sha256"], request.get("request_id"),
        )
        if identity["attempt_id"] != expected_attempt_id:
            raise RunnerError("attempt identity differs from its registered request")
    fresh_private_directory(attempt_dir)
    root = attempt_dir
    request_path = root / "request.json"
    response_path = root / "response.json"
    evidence_dir = root / "evidence"
    stdout_path = root / "stdout.log"
    stderr_path = root / "stderr.log"
    fresh_private_directory(evidence_dir)
    private_record(request_path, request)
    request_binding = file_binding(request_path)
    command = [str(harness), "--aps-request", str(request_path), "--aps-response", str(response_path),
               "--aps-evidence-dir", str(evidence_dir)]
    private_record(root / "started.json", {
        "version": VERSION, "protocol": PROTOCOL, "request_id": request.get("request_id"),
        "invocation_nonce": request.get("invocation_nonce"), "command": command,
        "request": request_binding, "harness": expected_harness_binding,
        "timeout_seconds": timeout_seconds, "started_ns": time.time_ns(), **identity,
    })
    monotonic_started = time.monotonic_ns()
    completion_kind = "spawn_failed"
    process: subprocess.Popen[bytes] | None = None
    returncode: int | None = None
    process_error: str | None = None
    timed_out = False
    physical = None
    try:
        # Explicit modes also protect partial files if the caller's umask is permissive.
        with os.fdopen(os.open(stdout_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as stdout, \
             os.fdopen(os.open(stderr_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as stderr:
            if expected_harness_binding is not None and verify_harness(harness) != dict(expected_harness_binding):
                raise RunnerError("harness executable changed before invocation")
            process = subprocess.Popen(command, stdin=subprocess.DEVNULL, stdout=stdout, stderr=stderr,
                                       start_new_session=True, umask=0o077)
            process_group = process.pid
            completion_kind = "interrupted"
            try:
                returncode = process.wait(timeout=timeout_seconds)
                completion_kind = "exited"
            except subprocess.TimeoutExpired as error:
                timed_out = True
                completion_kind = "outer_deadline"
                raise RunnerError(f"real-process harness exceeded its {timeout_seconds}-second deadline") from error
            if _process_group_exists(process_group):
                raise RunnerError("real-process harness exited while owned child processes remained")
            # Retain this actual completed wait plus first absence observation.
            # A later reused numeric PGID does not belong to this child.
            physical = {'pid': process.pid, 'exit_code': returncode,
                        'physical_wait_completed': True, 'group_absence_observed': True}
            stdout.flush()
            stderr.flush()
            os.fsync(stdout.fileno())
            os.fsync(stderr.fileno())
    except OSError as error:
        process_error = str(error)
        raise RunnerError(f"real-process harness invocation failed; retained {root}: {error}") from error
    except BaseException as error:
        process_error = str(error) or type(error).__name__
        raise
    finally:
        if process is not None and physical is None:
            # Hold the actual child through cancellation, timeout and receipt
            # failure. Late natural exit cannot erase the original outcome.
            physical = campaign_lifetime.wait_owned_process(process, group=True)
            returncode = physical['exit_code']
        owned_group_gone = process is None or (physical is not None
            and physical['physical_wait_completed'] is True
            and physical['group_absence_observed'] is True)
        try:
            bindings_unchanged = file_binding(request_path) == request_binding and (
                expected_harness_binding is None or verify_harness(harness) == dict(expected_harness_binding)
            )
        except (OSError, RunnerError):
            bindings_unchanged = False
        private_record(root / "process-outcome.json", {
            "version": VERSION, "protocol": PROTOCOL, "request_id": request.get("request_id"),
            "finished_ns": time.time_ns(), "pid": None if process is None else process.pid,
            "invocation_nonce": request.get("invocation_nonce"), **identity,
            "completion_kind": completion_kind,
            "elapsed_ms": (time.monotonic_ns() - monotonic_started) // 1_000_000,
            "owned_process_group_gone": owned_group_gone, "bindings_unchanged": bindings_unchanged,
            "exit_code": returncode, "timed_out": timed_out, "error": process_error,
            "passed": process_error is None and returncode == 0 and owned_group_gone and bindings_unchanged,
            "retained_files": retained_file_inventory(root),
        })
    try:
        if file_binding(request_path) != request_binding:
            raise RunnerError("harness changed its bound request; original digest retained in started.json")
        if expected_harness_binding is not None and verify_harness(harness) != dict(expected_harness_binding):
            raise RunnerError("harness executable changed during invocation")
        if returncode != 0:
            raise RunnerError(f"real-process harness exited {returncode}; raw streams retained at {root}")
        if response_path.is_symlink() or not response_path.is_file():
            raise RunnerError("harness exited successfully without a regular response file")
        response_binding = file_binding(response_path)
        if response_binding["bytes"] > MAX_HARNESS_RESPONSE_BYTES:
            raise RunnerError("harness response exceeds the bounded response size")
        response = read_bound_json_file(response_path, response_binding, "harness response")
        expected_root_names = {"request.json", "response.json", "evidence", "stdout.log", "stderr.log",
                               "started.json", "process-outcome.json"}
        if {entry.name for entry in root.iterdir()} != expected_root_names:
            raise RunnerError("harness wrote an undeclared protocol file")
    except BaseException as error:
        private_record(root / "response-outcome.json", {
            "version": VERSION, "protocol": PROTOCOL, "passed": False,
            "error": str(error) or type(error).__name__, "retained_files": retained_file_inventory(root),
        })
        raise
    private_record(root / "response-outcome.json", {
        "version": VERSION, "protocol": PROTOCOL, "passed": True, "response": response_binding,
    })
    return response, evidence_dir, response_path, response_binding


def copy_bound_file(
    source: Path,
    destination: Path,
    *,
    expected: Mapping[str, Any] | None = None,
) -> dict[str, Any]:
    """Copy one bound regular file and verify source and destination identity."""

    before = file_binding(source)
    if expected is not None and before != dict(expected):
        raise RunnerError(f"source evidence changed before copy: {source}")
    try:
        destination.parent.mkdir(parents=True, exist_ok=True)
    except OSError as error:
        raise OutputPublicationError("cannot create the evidence output directory") from error
    descriptor, metadata = _open_regular_nofollow(source)
    digest = hashlib.sha256()
    copied_bytes = 0
    phase = "output"
    try:
        with os.fdopen(descriptor, "rb") as input_stream, destination.open(
            "xb"
        ) as output_stream:
            while True:
                phase = "source"
                chunk = input_stream.read(1024 * 1024)
                phase = "output"
                if not chunk:
                    break
                digest.update(chunk)
                copied_bytes += len(chunk)
                output_stream.write(chunk)
    except OSError as error:
        if phase == "output":
            raise OutputPublicationError("cannot write the bound evidence destination") from error
        raise RunnerError(f"cannot read bound evidence {source}: {error}") from error
    copied_binding = {"sha256": digest.hexdigest(), "bytes": copied_bytes}
    if metadata.st_size != copied_bytes or copied_binding != before:
        raise RunnerError(f"source evidence changed while copied: {source}")
    if file_binding(destination) != before:
        raise RunnerError(f"copied evidence changed bytes: {source}")
    return before


def archive_harness_response(
    response_path: Path,
    response_binding: Mapping[str, Any],
    publication_root: Path,
    request_id: str,
) -> dict[str, Any]:
    """Archive the exact validated harness-response bytes as an operator log."""

    path = publication_root / "harness-responses" / f"{request_id}.json"
    copy_bound_file(response_path, path, expected=response_binding)
    return {
        "kind": "operator_log",
        **file_binding(path, relative_to=publication_root),
    }


def write_benchmark_csv(path: Path, rows: Sequence[Mapping[str, Any]]) -> None:
    """Write a flat raw CSV companion without replacing the canonical JSONL."""

    stage_names = list(benchmark_report.REQUIRED_PRIVATE_STAGES)
    fieldnames = [
        "version",
        "protocol",
        "commit",
        "attempt_id",
        "hardware_sha256",
        "hardware_profile_sha256",
        "configuration_sha256",
        "profile",
        "participants",
        "seed",
        "request_id",
        "invocation_nonce",
        "session_id",
        "session_invocation_nonce",
        "session_attempt_index",
        "workload_manifest_sha256",
        "economic_vector_sha256",
        "warmup",
        *[f"stage_ms_{stage}" for stage in stage_names],
        *benchmark_report.RESOURCE_FIELDS,
    ]
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fieldnames)
        writer.writeheader()
        for row in rows:
            flattened = {key: row[key] for key in fieldnames if key in row}
            for stage in stage_names:
                flattened[f"stage_ms_{stage}"] = row["stages_ms"].get(stage, "")
            writer.writerow(flattened)


def write_fault_csv(path: Path, rows: Sequence[Mapping[str, Any]]) -> None:
    """Write one flat row for every controlled fault trial."""

    fieldnames = [
        "participants",
        "seed",
        "run",
        "collection",
        "trial_index",
        "fault",
        "control_acknowledged",
        "healed",
        "converged",
        "partial_visibility_observed",
        "control_transcript_sha256",
        "control_transcript_record",
        "observation_capture_sha256",
        "observation_capture_record",
    ]
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fieldnames)
        writer.writeheader()
        for row in rows:
            for collection in (
                "loss_trials",
                "phase_cut_partitions",
                "crash_recoveries",
            ):
                for index, trial in enumerate(row[collection]):
                    if collection == "loss_trials":
                        fault = f"{trial['phase']}:{trial['loss_percent']}"
                        acknowledged = trial["control_acknowledged"]
                        healed = trial["healed"]
                    elif collection == "phase_cut_partitions":
                        fault = trial["cut"]
                        acknowledged = trial["control_acknowledged"]
                        healed = trial["healed"]
                    else:
                        fault = trial["boundary"]
                        acknowledged = trial["process_restarted"]
                        healed = trial["durable_state_reconciled"]
                    writer.writerow(
                        {
                            "participants": row["participants"],
                            "seed": row["seed"],
                            "run": row["run"],
                            "collection": collection,
                            "trial_index": index,
                            "fault": fault,
                            "control_acknowledged": acknowledged,
                            "healed": healed,
                            "converged": trial["converged"],
                            "partial_visibility_observed": trial[
                                "partial_visibility_observed"
                            ],
                            "control_transcript_sha256": trial[
                                "control_transcript_sha256"
                            ],
                            "control_transcript_record": trial[
                                "control_transcript_record"
                            ],
                            "observation_capture_sha256": trial[
                                "observation_capture_sha256"
                            ],
                            "observation_capture_record": trial[
                                "observation_capture_record"
                            ],
                        }
                    )


def differential_pair_manifest(
    publication_root: Path, commit: str
) -> dict[str, Any]:
    """Bind every left/right privacy surface in canonical order."""

    pairs = []
    for surface in sorted(SURFACE_FILES):
        relative_name = SURFACE_FILES[surface]
        left = publication_root / "leakage" / "left" / relative_name
        right = publication_root / "leakage" / "right" / relative_name
        left_binding = file_binding(left, relative_to=publication_root)
        right_binding = file_binding(right, relative_to=publication_root)
        if (
            surface in REQUIRED_DIFFERENTIAL_STATE_CHANGES
            and left_binding["sha256"] == right_binding["sha256"]
        ):
            raise RunnerError(
                f"differential surface {surface} did not change when secrets changed"
            )
        pairs.append(
            {
                "surface": surface,
                "relative_name": relative_name,
                "left": left_binding,
                "right": right_binding,
            }
        )
    return {
        "version": VERSION,
        "protocol": PROTOCOL,
        "commit": commit,
        "left_root": "leakage/left",
        "right_root": "leakage/right",
        "pairs": pairs,
        "passed": True,
    }


def validate_publication_fragment(
    publication_root: Path,
    artifacts: Sequence[Mapping[str, Any]],
    *,
    commit: str,
    admission,
) -> None:
    """Replay every strict final-bundle validator applicable to this fragment."""

    unknown_kinds = {
        artifact["kind"]
        for artifact in artifacts
        if artifact["kind"] not in release_evidence.REQUIRED_ARTIFACT_KINDS
    }
    if unknown_kinds:
        raise RunnerError(
            "publication fragment uses unknown artifact kinds: "
            f"{sorted(unknown_kinds)}"
        )
    artifact_objects = [
        release_evidence.Artifact(
            kind=artifact["kind"],
            path=PurePosixPath(artifact["path"]),
            sha256=artifact["sha256"],
            bytes=artifact["bytes"],
        )
        for artifact in artifacts
    ]
    by_path = {artifact.path: artifact for artifact in artifact_objects}
    if len(by_path) != len(artifact_objects):
        raise RunnerError("publication fragment contains duplicate paths")
    hardware = [
        artifact
        for artifact in artifact_objects
        if artifact.kind == "hardware_description"
    ]
    configurations = [
        artifact
        for artifact in artifact_objects
        if artifact.kind == "configuration_manifest"
    ]
    fault_raw = [
        artifact
        for artifact in artifact_objects
        if artifact.kind == "real_network_fault_raw"
    ]
    fault_reports = [
        artifact
        for artifact in artifact_objects
        if artifact.kind == "real_network_fault_report"
    ]
    benchmark_raw = [
        artifact for artifact in artifact_objects if artifact.kind == "benchmark_raw"
    ]
    benchmark_reports = [
        artifact for artifact in artifact_objects if artifact.kind == "benchmark_report"
    ]
    leakage_reports = [
        artifact for artifact in artifact_objects if artifact.kind == "leakage_report"
    ]
    if not (
        len(hardware)
        == len(configurations)
        == len(fault_reports)
        == len(benchmark_reports)
        == len(leakage_reports)
        == 1
        and fault_raw
        and benchmark_raw
    ):
        raise RunnerError(
            "publication fragment lacks a unique required report or raw input"
        )
    hardware_path = publication_root.joinpath(*hardware[0].path.parts)
    hardware_profile_sha256 = release_evidence._validate_hardware_description(
        hardware_path, commit=commit
    )
    configuration_digests = release_evidence._validate_configuration_manifest(
        publication_root.joinpath(*configurations[0].path.parts),
        root=publication_root,
        commit=commit,
        artifacts_by_path=by_path,
    )
    release_evidence._validate_fault_report(
        publication_root.joinpath(*fault_reports[0].path.parts),
        raw_artifacts=fault_raw,
        artifacts=artifact_objects,
        root=publication_root,
        commit=commit,
        hardware_sha256=hardware[0].sha256,
        configuration_sha256_by_participants=configuration_digests,
    )
    release_evidence._validate_leakage_report(
        publication_root.joinpath(*leakage_reports[0].path.parts),
        artifact_objects,
        publication_root,
        commit,
    )
    benchmark_paths = [
        publication_root.joinpath(*artifact.path.parts) for artifact in benchmark_raw
    ]
    release_evidence.validate_retained_benchmark_publication(root=publication_root,artifacts=artifact_objects,
        commit=commit,hardware_sha256=hardware[0].sha256,hardware_profile_sha256=hardware_profile_sha256,
        configuration_sha256_by_participants=configuration_digests,admission=admission)



def validate_smoke_prerequisite(
    campaign_root: Path, *, source_root: Path, commit: str
) -> dict[str, Any]:
    """Require the complete signed ten-run gate before release experiments.

    Raw smoke evidence remains in its owner-only directory. The publication
    records its content binding and source/executable identities, without
    copying private process configuration or local filesystem paths.
    """

    # Import lazily: the smoke reader reuses this module's strict state decoder.
    import private_settlement_smoke_campaign as smoke_campaign

    try:
        campaign = smoke_campaign.validate_campaign(
            campaign_root, expected_commit=commit, kind="registered_release_smoke"
        )
        if smoke_campaign.source_seal(source_root.resolve(strict=True), commit) != campaign["source"]:
            raise RunnerError("execution source differs from the signed smoke source")
        binding = file_binding(campaign_root / "campaign.json")
        if read_bound_json_file(
            campaign_root / "campaign.json", binding, "smoke campaign"
        ) != campaign:
            raise RunnerError("smoke campaign changed after validation")
    except (smoke_campaign.release_runner.RunnerError, OSError, ValueError, KeyError, TypeError) as error:
        raise RunnerError(f"ten-run N=3 smoke prerequisite failed: {error}") from error
    return {
        "version": VERSION,
        "protocol": PROTOCOL,
        "kind": "smoke_campaign_prerequisite",
        "commit": commit,
        "campaign_sha256": binding["sha256"],
        "campaign_bytes": binding["bytes"],
        "source_tree": campaign["source"]["tree"],
        "source_sha256": campaign["source"]["source_sha256"],
        "validator_sha256": campaign["artifacts"]["validator"]["sha256"],
        "integration_sha256": campaign["artifacts"]["integration"]["sha256"],
        "runs": smoke_campaign.RUN_COUNT,
        "passed": True,
    }


def frozen_plan_input_records(plan: Mapping[str, Any], root: Path) -> list[Mapping[str, Any]]:
    """Resolve the exact transitive input bindings already declared by a frozen plan."""

    records = [plan[key] for key in ("hardware", "canary_manifest", "configuration_manifest")]
    if plan["benchmark_baseline"] is not None:
        records.append(plan["benchmark_baseline"])
    manifest_path = regular_file_under(root, safe_relative_path(plan["configuration_manifest"]["path"], "configuration manifest"), "configuration manifest")
    configuration_manifest = read_bound_json_file(manifest_path,
        {key: plan["configuration_manifest"][key] for key in ("sha256", "bytes")}, "configuration manifest")
    records.extend(configuration_manifest["configurations"])
    records.extend(plan["workload_manifests"])
    return records


def retain_frozen_plan_inputs(
    plan_path: Path, destination: Path, *, expected_plan_binding: Mapping[str, Any],
) -> dict[str, Any]:
    """Retain exact plan bytes and every transitive input at its original locator."""

    plan, root = load_plan(plan_path)
    if file_binding(plan_path) != dict(expected_plan_binding):
        raise RunnerError("plan changed before its controlled inputs were retained")
    copy_bound_file(plan_path, destination / "frozen-plan.json", expected=expected_plan_binding)
    records = frozen_plan_input_records(plan, root)
    seen = {"frozen-plan.json", "registered-scope.json", "campaign-closure.json", "attempts", "sessions"}
    for record in records:
        relative = safe_relative_path(record["path"], "frozen plan input")
        if relative.as_posix() in seen or relative.parts[0] in {"attempts", "sessions", "publication"}:
            raise RunnerError("frozen plan input collides with an accounting protocol locator")
        seen.add(relative.as_posix())
        source = regular_file_under(root, relative, "frozen plan input")
        target = destination.joinpath(*relative.parts)
        copy_bound_file(source, target, expected={key: record[key] for key in ("sha256", "bytes")})
        target.chmod(0o600)
    (destination / "frozen-plan.json").chmod(0o600)
    if file_binding(plan_path) != dict(expected_plan_binding):
        raise RunnerError("plan changed while its controlled inputs were retained")
    return plan


def qualify_benchmark_scope(held):
    """Require the full retained denominator and frozen grouped-statistical minima."""
    import private_settlement_retained_scope_publication as publication
    report=publication.build_report(held,held.plans[0]['requirements']['bootstrap_iterations'])
    publication.require_qualified(report)
    return report



def archive_benchmark_scope(held, publication_root):
    """Copy and independently replay the complete immutable session evidence cut."""
    import private_settlement_retained_scope_publication as publication
    return publication.archive(held,publication_root)



def close_unstarted_campaign(
    scope_path: Path, *, campaign_id: str, plan_path: Path, source_root: Path,
    harness: Path, smoke_campaign: Path, worker_path: Path, validator_path: Path,
) -> Path:
    """Exclusively close a never-launched slot under the same native admission."""
    import private_settlement_campaign_execution as execution
    owner = execution.CampaignExecution()
    plan, _ = load_plan(plan_path)
    plan_binding = file_binding(plan_path)
    _, scope_binding = load_benchmark_scope(scope_path,campaign_id=campaign_id,
        plan_binding=plan_binding,deadline_policy=plan["benchmark_accounting"])
    verify_source_checkout(source_root,plan["commit"])
    if verify_harness(harness) != plan["harness"]:
        raise RunnerError("unstarted plan harness differs from admission")
    prerequisite = validate_smoke_prerequisite(smoke_campaign,source_root=source_root,commit=plan["commit"])
    owner.admit(source_root=source_root,harness=harness,smoke_campaign=smoke_campaign,plan=plan,
        worker_path=worker_path,validator_path=validator_path,prerequisite=prerequisite)
    output = scope_path.parent / "campaigns" / campaign_id
    require_external_output(output,source_root)
    output.parent.mkdir(parents=True,exist_ok=True)
    fresh_private_directory(output)
    previous_umask = os.umask(0o077)
    try:
        retained = retain_frozen_plan_inputs(plan_path,output,expected_plan_binding=plan_binding)
        if retained != plan:
            raise RunnerError("plan inputs changed during exclusive unstarted closure")
        copy_bound_file(scope_path,output / "registered-scope.json",expected=scope_binding)
        owner.revalidate()
        verify_source_checkout(source_root,plan["commit"])
        if (file_binding(scope_path) != scope_binding or file_binding(plan_path) != plan_binding
                or verify_harness(harness) != plan["harness"]
                or validate_smoke_prerequisite(smoke_campaign,source_root=source_root,commit=plan["commit"]) != prerequisite):
            raise RunnerError("unstarted closure admission changed")
        result = close_benchmark_campaign(output,plan=plan,scope_sha256=scope_binding["sha256"],
            campaign_id=campaign_id,plan_sha256=plan_binding["sha256"],reason="not_run",
            scope_path=scope_path,validate_success=owner.callback)
        return result['path']
    finally:
        os.umask(previous_umask)


def retained_accounting_bytes(path: Path, *, optional: bool = False) -> bytes | None:
    """Read one bounded immutable accounting record without following symlinks."""

    if path.is_symlink() or path.resolve(strict=False) != path:
        raise RunnerError("accounting record path is not canonical")
    if optional and not path.exists():
        return None
    descriptor, metadata = _open_regular_nofollow(path)
    with os.fdopen(descriptor, "rb") as stream:
        if metadata.st_size > MAX_HARNESS_RESPONSE_BYTES:
            raise RunnerError("accounting record exceeds the bounded protocol size")
        raw = stream.read(MAX_HARNESS_RESPONSE_BYTES + 1)
        after = os.fstat(stream.fileno())
    endpoint = path.lstat()
    stable = ("st_dev", "st_ino", "st_mode", "st_size", "st_mtime_ns", "st_ctime_ns")
    if (len(raw) != metadata.st_size
            or any(getattr(metadata, field) != getattr(after, field) or
                   getattr(metadata, field) != getattr(endpoint, field) for field in stable)):
        raise RunnerError("accounting record changed during its authenticated read")
    return raw


def collect_benchmark_scope(scope_path, **admission):
    """Hold complete retained providers under mandatory source and native admission."""
    import private_settlement_registered_session_replay as replay
    return replay.open_admitted_scope(scope_path,**admission)



def write_benchmark_scope_accounting(scope_path, output, *, source_root, plan_harness,smoke_campaign,worker_path,validator_path):
    """Publish exact closed-scope counts; incomplete rows never become successes."""
    require_external_output(output,source_root)
    with collect_benchmark_scope(scope_path,source_root=source_root,plan_harness=plan_harness,
            smoke_campaign=smoke_campaign,worker_path=worker_path,validator_path=validator_path) as held:
        result=held.result['accounting']
    output.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
    private_record(output,result)
    return output



def close_benchmark_campaign(
    root: Path, *, plan: Mapping[str, Any], scope_sha256: str,
    campaign_id: str, plan_sha256: str, reason: str, scope_path: Path,
    validate_success: Any,
) -> dict[str, Any]:
    """Close exact retained session owners using canonical shared accounting.

Source/native admission and campaign prefix authorization belong to the caller.
The mandatory callback keeps closure on retained session owners; there is no
one-process-per-attempt path.
The execution and exclusive unstarted owners supply the mandatory scope and
independently admitted native sample replay callback.
    """
    import private_settlement_campaign_closure as retained_closure
    return retained_closure.close_retained_campaign(root,plan=plan,scope_path=scope_path,
        scope_sha256=scope_sha256,campaign_id=campaign_id,plan_sha256=plan_sha256,
        reason=reason,validate_success=validate_success)


def execute_plan(plan_path: Path, output_dir: Path, *, source_root: Path, harness: Path,
                 smoke_campaign: Path, scope_path: Path, campaign_id: str,
                 worker_path: Path, validator_path: Path) -> Path:
    """Execute the canonical full plan with one native owner per retained session."""
    import private_settlement_campaign_execution as execution
    return execution.execute_plan(plan_path,output_dir,source_root=source_root,harness=harness,
        smoke_campaign=smoke_campaign,scope_path=scope_path,campaign_id=campaign_id,
        worker_path=worker_path,validator_path=validator_path)


def _execute_retained_plan(
    plan_path: Path,
    output_dir: Path,
    *,
    source_root: Path,
    harness: Path,
    smoke_campaign: Path,
    scope_path: Path,
    campaign_id: str,
    worker_path: Path, validator_path: Path, owner: Any,
) -> Path:
    """Retain every attempt and denominator; publish a fragment only after complete validation."""

    import private_settlement_campaign_execution as retained_execution
    if output_dir.exists():
        raise RunnerError(f"execution output already exists: {output_dir}")
    require_external_output(output_dir, source_root)
    plan, plan_root = load_plan(plan_path)
    timeout_seconds = plan["benchmark_accounting"]["outer_timeout_ms"] // 1000
    validate_campaign_timeout(plan["jobs"], timeout_seconds)
    plan_file_binding = file_binding(plan_path)
    verify_source_checkout(source_root, plan["commit"])
    harness_binding = verify_harness(harness)
    if harness_binding != plan["harness"]:
        raise RunnerError("harness executable differs from the frozen plan")
    smoke_prerequisite = validate_smoke_prerequisite(
        smoke_campaign, source_root=source_root, commit=plan["commit"]
    )

    owner.admit(source_root=source_root,harness=harness,smoke_campaign=smoke_campaign,
        plan=plan,worker_path=worker_path,validator_path=validator_path,prerequisite=smoke_prerequisite)

    scope, scope_binding = load_benchmark_scope(
        scope_path, campaign_id=campaign_id, plan_binding=plan_file_binding,
        deadline_policy=plan["benchmark_accounting"],
    )
    expected_output = scope_path.parent.resolve(strict=True) / "campaigns" / campaign_id
    if output_dir != expected_output:
        raise RunnerError("campaign output must use its unique registered scope locator")
    campaign_identity = {"scope_sha256": scope_binding["sha256"], "campaign_id": campaign_id,
                         "plan_sha256": plan_file_binding["sha256"]}
    parent = output_dir.parent.resolve()
    parent.mkdir(parents=True, exist_ok=True)
    fresh_private_directory(output_dir)
    staging = output_dir
    owner.output_root = staging
    previous_umask = os.umask(0o077)
    completed_jobs: list[dict[str, Any]] = []
    active_job: dict[str, Any] | None = None
    active_attempt: Path | None = None
    stage = "foundation"
    try:
        private_record(staging / "started.json", {
            "version": VERSION, "protocol": PROTOCOL, "commit": plan["commit"],
            "started_ns": time.time_ns(), "planned_jobs": len(plan["jobs"]),
            "plan": plan_file_binding, "harness": harness_binding, **campaign_identity,
        })
        retained_plan = retain_frozen_plan_inputs(plan_path, staging, expected_plan_binding=plan_file_binding)
        if retained_plan != plan:
            raise RunnerError("plan inputs changed before execution foundation")
        copy_bound_file(scope_path, staging / "registered-scope.json", expected=scope_binding)
        attempts = staging / "attempts"
        fresh_private_directory(attempts)
        fresh_private_directory(staging / "runtime")
        publication = staging / "publication"
        fresh_private_directory(publication)
        artifacts: list[dict[str, Any]] = []
        smoke_receipt = publication / "smoke-prerequisite-v1.json"
        write_json(smoke_receipt, smoke_prerequisite)
        artifacts.append(
            {"kind": "operator_log", **file_binding(smoke_receipt, relative_to=publication)}
        )
        publication_plan = publication / "run-plan-v1.json"
        copy_bound_file(plan_path, publication_plan, expected=plan_file_binding)
        artifacts.append(
            {
                "kind": "operator_log",
                **file_binding(publication_plan, relative_to=publication),
            }
        )
        foundation = (
            ("hardware", "hardware-description-v1.json", "hardware_description"),
            ("canary_manifest", "canary-manifest-v1.json", "canary_manifest"),
            (
                "configuration_manifest",
                "configuration-manifest-v1.json",
                "configuration_manifest",
            ),
        )
        for plan_key, destination_name, kind in foundation:
            source = regular_file_under(
                plan_root,
                safe_relative_path(plan[plan_key]["path"], plan_key),
                f"plan.{plan_key}",
            )
            destination = publication / destination_name
            copy_bound_file(
                source,
                destination,
                expected={
                    "sha256": plan[plan_key]["sha256"],
                    "bytes": plan[plan_key]["bytes"],
                },
            )
            artifacts.append(
                {"kind": kind, **file_binding(destination, relative_to=publication)}
            )
        configuration_manifest = read_json_file(
            publication / "configuration-manifest-v1.json",
            "publication configuration manifest",
        )
        for row in configuration_manifest["configurations"]:
            relative = safe_relative_path(row["path"], "configuration.path")
            source = regular_file_under(
                plan_root, relative, "plan configuration"
            )
            destination = publication.joinpath(*relative.parts)
            copy_bound_file(
                source,
                destination,
                expected={"sha256": row["sha256"], "bytes": row["bytes"]},
            )
            artifacts.append(
                {
                    "kind": "configuration",
                    **file_binding(destination, relative_to=publication),
                }
            )

        fault_rows: list[dict[str, Any]] = []
        benchmark_rows: list[dict[str, Any]] = []
        leakage_counts: dict[str, dict[str, int]] = {}
        dispatched_sessions = set()
        for ordinal, job in enumerate(plan["jobs"], 1):
            owner.lifetime.require_launch()
            if job["kind"] == "benchmark":
                sid = job["session_id"]
                if sid in dispatched_sessions:
                    continue
                descriptor = next(row for row in plan["benchmark_sessions"] if row["session_id"] == sid)
                stage = "retained_session"
                active_job = {"kind": "benchmark_session", "session_id": sid, "first_ordinal": ordinal,
                              **campaign_identity}
                active_attempt = None
                session, grouped, samples, completed, complete = owner.run_session(descriptor,
                    root=staging,plan=plan,completed_ids=[row["request_id"] for row in completed_jobs])
                benchmark_rows.extend(samples)
                completed_jobs.extend(completed)
                for sample in samples:
                    current_ordinal = next(index for index, current in grouped if current["request_id"] == sample["request_id"])
                    response_path = attempts / f"{current_ordinal:05}-{sample['request_id']}" / "response.json"
                    artifacts.append(archive_harness_response(response_path,file_binding(response_path),
                        publication,sample["request_id"]))
                if not complete:
                    raise RunnerError("retained session stopped before every registered attempt was accepted")
                dispatched_sessions.add(sid)
                active_job = active_attempt = None
                continue
            execution_job = {
                **job,
                "invocation_nonce": os.urandom(32).hex(),
                "attempt_id": attempt_accounting.registered_attempt_id(
                    scope_binding["sha256"], campaign_id, plan_file_binding["sha256"], job["request_id"],
                ),
            }
            active_job = {"ordinal": ordinal, "request_id": job["request_id"],
                          "kind": job["kind"], "invocation_nonce": execution_job["invocation_nonce"],
                          "attempt_id": execution_job["attempt_id"], **campaign_identity}
            stage = "request"
            active_attempt = attempts / f"{ordinal:05}-{job['request_id']}"
            request = build_request(plan, plan_root, execution_job)
            stage = "invocation"
            (
                response,
                evidence_dir,
                response_path,
                response_binding,
            ) = invoke_harness(
                harness,
                request,
                attempt_dir=active_attempt,
                timeout_seconds=timeout_seconds,
                expected_harness_binding=plan["harness"],
                accounting_identity={**campaign_identity, "attempt_id": execution_job["attempt_id"]},
            )
            stage = "validation"
            sample_binding = None
            try:
                if job["kind"] == "fault":
                    raw, fault_artifacts = materialize_fault_response(
                        response,
                        plan=plan,
                        job=execution_job,
                        evidence_dir=evidence_dir,
                        publication_root=publication,
                    )
                    fault_rows.append(raw)
                    artifacts.extend(fault_artifacts)
                else:
                    counts, surfaces = validate_leakage_response(
                        response,
                        plan=plan,
                        job=execution_job,
                        evidence_dir=evidence_dir,
                    )
                    leakage_counts[job["variant"]] = counts
                    for surface, source, expected_binding in surfaces:
                        destination = (
                            publication
                            / "leakage"
                            / job["variant"]
                            / SURFACE_FILES[surface]
                        )
                        copy_bound_file(
                            source, destination, expected=expected_binding
                        )
                        artifacts.append(
                            {
                                "kind": surface,
                                **file_binding(destination, relative_to=publication),
                            }
                        )
                    provenance_path = (
                        publication
                        / "leakage"
                        / f"capture-provenance-{job['variant']}.json"
                    )
                    copy_bound_file(
                        response_path,
                        provenance_path,
                        expected=response_binding,
                    )
                    artifacts.append(
                        {
                            "kind": "leakage_capture_provenance",
                            **file_binding(provenance_path, relative_to=publication),
                        }
                    )
                artifacts.append(
                    archive_harness_response(
                        response_path,
                        response_binding,
                        publication,
                        job["request_id"],
                    )
                )
            except BaseException as error:
                private_record(active_attempt / "validation-outcome.json", {
                    "version": VERSION, "protocol": PROTOCOL, **active_job,
                    "passed": False, "stage": stage, "error": str(error) or type(error).__name__,
                    "validation_kind": ("interrupted" if isinstance(error, (KeyboardInterrupt, SystemExit)) else
                                        "publication_failed" if isinstance(error, OutputPublicationError) else "rejected"),
                    "finished_ns": time.time_ns(),
                })
                raise
            private_record(active_attempt / "validation-outcome.json", {
                "version": VERSION, "protocol": PROTOCOL, **active_job,
                "passed": True, "validation_kind": "accepted", "response": response_binding,
                "sample": sample_binding, "finished_ns": time.time_ns(),
            })
            completed_jobs.append(active_job)
            active_job = None
            active_attempt = None
            if ordinal % 25 == 0:
                print(
                    f"validated {ordinal}/{len(plan['jobs'])} real-process jobs",
                    file=sys.stderr,
                )

        stage = "reports"
        if len(fault_rows) != len(PARTICIPANTS) * len(
            plan["requirements"]["seeds"]
        ):
            raise RunnerError("fault harness did not return the complete matrix")
        expected_benchmarks = sum(job["kind"] == "benchmark" for job in plan["jobs"])
        if len(benchmark_rows) != expected_benchmarks:
            raise RunnerError("benchmark harness did not return the complete matrix")
        if set(leakage_counts) != {"left", "right"}:
            raise RunnerError(
                "leakage harness did not return both differential variants"
            )

        fault_raw_path = publication / "raw" / "faults.jsonl"
        write_jsonl(fault_raw_path, fault_rows)
        artifacts.append(
            {
                "kind": "real_network_fault_raw",
                **file_binding(fault_raw_path, relative_to=publication),
            }
        )
        fault_report_value = fault_report.build_report(
            fault_report.load_runs([fault_raw_path]),
            fault_report.input_bindings([fault_raw_path]),
        )
        fault_report_path = publication / "reports" / "fault-report-v1.json"
        write_json(fault_report_path, fault_report_value)
        artifacts.append(
            {
                "kind": "real_network_fault_report",
                **file_binding(fault_report_path, relative_to=publication),
            }
        )
        fault_csv = publication / "raw" / "faults.csv"
        write_fault_csv(fault_csv, fault_rows)
        artifacts.append(
            {"kind": "operator_log", **file_binding(fault_csv, relative_to=publication)}
        )

        benchmark_raw_path = publication / "raw" / "benchmarks.jsonl"
        write_jsonl(benchmark_raw_path, benchmark_rows)
        artifacts.append(
            {
                "kind": "benchmark_raw",
                **file_binding(benchmark_raw_path, relative_to=publication),
            }
        )
        benchmark_csv = publication / "raw" / "benchmarks.csv"
        write_benchmark_csv(benchmark_csv, benchmark_rows)
        artifacts.append(
            {
                "kind": "operator_log",
                **file_binding(benchmark_csv, relative_to=publication),
            }
        )

        count_paths: dict[str, Path] = {}
        for variant in ("left", "right"):
            path = publication / "leakage" / f"traffic-counts-{variant}.json"
            write_json(
                path,
                {"version": VERSION, "channels": leakage_counts[variant]},
            )
            count_paths[variant] = path
            artifacts.append(
                {
                    "kind": "traffic_count_manifest",
                    **file_binding(path, relative_to=publication),
                }
            )
        pair_manifest_path = publication / "leakage" / "differential-pairs-v1.json"
        write_json(
            pair_manifest_path,
            differential_pair_manifest(publication, plan["commit"]),
        )
        artifacts.append(
            {
                "kind": "differential_pair_manifest",
                **file_binding(pair_manifest_path, relative_to=publication),
            }
        )

        scannable = [
            publication.joinpath(
                *safe_relative_path(artifact["path"], "artifact.path").parts
            )
            for artifact in artifacts
            if artifact["kind"] in release_evidence.REQUIRED_LEAKAGE_ARTIFACT_KINDS
            or artifact["kind"] == "traffic_count_manifest"
        ]
        leakage_report_value = leakage_audit.run_audit(
            publication / "canary-manifest-v1.json",
            scannable,
            differential_left=publication / "leakage" / "left",
            differential_right=publication / "leakage" / "right",
            traffic_counts_left=count_paths["left"],
            traffic_counts_right=count_paths["right"],
        )
        leakage_report_path = publication / "reports" / "leakage-report-v1.json"
        write_json(leakage_report_path, leakage_report_value)
        if leakage_report_value["passed"] is not True:
            raise RunnerError(
                "leakage audit found a canary, public-shape, size, or "
                "traffic-count mismatch"
            )
        artifacts.append(
            {
                "kind": "leakage_report",
                **file_binding(leakage_report_path, relative_to=publication),
            }
        )

        artifacts.sort(key=lambda item: item["path"])
        if len({artifact["path"] for artifact in artifacts}) != len(artifacts):
            raise RunnerError("publication fragment contains a duplicate artifact path")
        fragment = {
            "version": VERSION,
            "protocol": PROTOCOL,
            "commit": plan["commit"],
            "publication_root": "publication",
            "real_process_campaign_complete": True,
            "publication_evidence": False,
            "smoke_campaign_prerequisite": smoke_prerequisite,
            "benchmark_baseline": (
                None
                if plan["benchmark_baseline"] is None
                else {
                    "sha256": plan["benchmark_baseline"]["sha256"],
                    "bytes": plan["benchmark_baseline"]["bytes"],
                }
            ),
            "reason": (
                "This retained campaign supplies validated job outputs. Final release "
                "reporting requires complete registered-scope accounting and separate "
                "independent release gates."
            ),
            "external_gates_not_covered": [
                "independent_audit",
                "doi_publication",
                "reproducible_build_and_sbom",
                "workspace_clippy_format_sdk_inventory_randomized_soak_privacy_reports",
            ],
            "artifacts": artifacts,
        }
        stage = "final_revalidation"
        if verify_harness(harness) != plan["harness"]:
            raise RunnerError("harness executable changed during the campaign")
        if file_binding(plan_path) != plan_file_binding:
            raise RunnerError("frozen run plan changed during the campaign")
        reloaded_plan, reloaded_root = load_plan(plan_path)
        if reloaded_plan != plan or reloaded_root != plan_root:
            raise RunnerError("frozen plan inputs changed during the campaign")
        verify_source_checkout(source_root, plan["commit"])
        if file_binding(scope_path) != scope_binding:
            raise RunnerError("registered campaign scope changed during execution")
        if validate_smoke_prerequisite(
            smoke_campaign, source_root=source_root, commit=plan["commit"]
        ) != smoke_prerequisite:
            raise RunnerError("ten-run smoke evidence changed during release experiments")
        private_record(staging / "campaign-validation.json", {
            "version": VERSION, "protocol": PROTOCOL, "passed": True,
            "planned_jobs": len(plan["jobs"]), "completed_jobs": completed_jobs,
            "finished_ns": time.time_ns(),
        })
        owner.revalidate()
        owner.close_completed_owners()
        owner.closure = close_benchmark_campaign(staging, plan=plan, reason="completed",
            scope_path=scope_path,validate_success=owner.callback,**campaign_identity)
        stage = "publication"
        publish_campaign_fragment(staging / "campaign-artifacts.json", fragment)
    except BaseException as error:
        reason = str(error) or type(error).__name__
        if active_attempt is not None and active_attempt.is_dir() and not (active_attempt / "validation-outcome.json").exists():
            private_record(active_attempt / "validation-outcome.json", {
                "version": VERSION, "protocol": PROTOCOL, **(active_job or {}),
                "passed": False, "stage": stage, "error": reason, "finished_ns": time.time_ns(),
                "validation_kind": "interrupted" if isinstance(error, (KeyboardInterrupt, SystemExit)) else "not_validated",
            })
        inventory_error = None
        try:
            durable_ids = retained_execution.durable_start_projection(staging,plan)
        except BaseException as inventory_failure:
            durable_ids = None
            inventory_error = type(inventory_failure).__name__
        private_record(staging / "failure.json", {
            "version": VERSION, "protocol": PROTOCOL, "passed": False, "stage": stage,
            "error": reason, "finished_ns": time.time_ns(), "planned_jobs": len(plan["jobs"]),
            "completed_jobs": completed_jobs, "failed_job": active_job,
            "durable_started_request_ids": durable_ids,"start_inventory_error": inventory_error,
            "retained_session_ids": list(owner.session_owners),
            "not_started_request_ids": None if durable_ids is None else [job["request_id"] for job in plan["jobs"]
                if job["request_id"] not in durable_ids],
        })
        if not (staging / "campaign-closure.json").exists():
            try:
                owner.revalidate()
                owner.close_completed_owners()
                owner.closure = close_benchmark_campaign(staging,plan=plan,reason="fail_fast",
                    scope_path=scope_path,validate_success=owner.callback,**campaign_identity)
            except BaseException as closure_error:
                owner.closure_error = closure_error
                private_record(staging / "closure-pending.json", {
                    "version": VERSION, "protocol": PROTOCOL, **campaign_identity,
                    "error": str(closure_error), "recorded_ns": time.time_ns(),
                })
        raise
    finally:
        os.umask(previous_umask)
    return output_dir / "campaign-artifacts.json"


def audit_finalized_scope_surfaces(
    publication: Path, artifacts: Sequence[Mapping[str, Any]], *, commit: str,
) -> dict[str, Any]:
    """Audit the final public bytes, retaining the result even when it fails."""

    by_path = {}
    by_kind: dict[str, list[Mapping[str, Any]]] = {}
    for artifact in artifacts:
        relative = safe_relative_path(artifact["path"], "final privacy artifact")
        if relative in by_path:
            raise RunnerError("final privacy inventory repeats an artifact path")
        by_path[relative] = release_evidence.Artifact(
            kind=artifact["kind"], path=relative,
            sha256=artifact["sha256"], bytes=artifact["bytes"],
        )
        by_kind.setdefault(artifact["kind"], []).append(artifact)
    if (len(by_kind.get("canary_manifest", [])) != 1
            or len(by_kind.get("differential_pair_manifest", [])) != 1
            or len(by_kind.get("traffic_count_manifest", [])) != 2
            or by_kind.get("leakage_report")):
        raise RunnerError("final privacy audit requires unique retained inputs and a fresh report")

    observed: dict[Path, dict[str, Any]] = {}
    def bound_path(artifact: Mapping[str, Any]) -> Path:
        path = regular_file_under(publication,
            safe_relative_path(artifact["path"], "final privacy artifact"), "final privacy artifact")
        expected = {key: artifact[key] for key in ("sha256", "bytes")}
        if file_binding(path) != expected:
            raise RunnerError("final privacy artifact differs from its retained binding")
        observed[path] = expected
        return path

    canary = bound_path(by_kind["canary_manifest"][0])
    pair_artifact = by_kind["differential_pair_manifest"][0]
    pair_path = bound_path(pair_artifact)
    pairs = read_bound_json_file(pair_path, observed[pair_path], "final differential pairs")
    release_evidence._validate_differential_pair_manifest(
        pair_path, commit=commit, root=publication, artifacts_by_path=by_path,
    )
    left = publication.joinpath(*safe_relative_path(pairs["left_root"], "final differential left root").parts)
    right = publication.joinpath(*safe_relative_path(pairs["right_root"], "final differential right root").parts)
    traffic = {}
    for artifact in by_kind["traffic_count_manifest"]:
        path = bound_path(artifact)
        if path.name in traffic:
            raise RunnerError("final traffic-count inventory repeats a canonical filename")
        traffic[path.name] = path
    if set(traffic) != {"traffic-counts-left.json", "traffic-counts-right.json"}:
        raise RunnerError("final traffic-count inventory differs from the canonical pair")
    scannable = [bound_path(artifact) for artifact in artifacts
                 if artifact["kind"] in release_evidence.REQUIRED_LEAKAGE_ARTIFACT_KINDS
                 or artifact["kind"] == "traffic_count_manifest"]
    report = leakage_audit.run_audit(
        canary, scannable, differential_left=left, differential_right=right,
        traffic_counts_left=traffic["traffic-counts-left.json"],
        traffic_counts_right=traffic["traffic-counts-right.json"],
    )
    report_path = publication / "reports" / "leakage-report-v1.json"
    report_path.parent.mkdir(parents=True, exist_ok=True)
    private_record(report_path, report)
    if any(file_binding(path) != expected for path, expected in observed.items()):
        raise RunnerError("final privacy inputs changed during the audit")
    if report["passed"] is not True:
        raise RunnerError("final privacy audit found a canary, differential, or traffic-count mismatch")
    return {"kind": "leakage_report", **file_binding(report_path, relative_to=publication)}


def finalize_registered_scope(scope_path,output_dir,*,qualification_campaign_id,source_root,plan_harness,smoke_campaign,worker_path,validator_path):
    """Retain all original release gates and exact source admission through publication."""
    admission=dict(source_root=source_root,plan_harness=plan_harness,smoke_campaign=smoke_campaign,
                   worker_path=worker_path,validator_path=validator_path)
    with collect_benchmark_scope(scope_path,**admission) as held:
        path,fragment=_finalize_held_scope(held,output_dir,qualification_campaign_id=qualification_campaign_id,
                                          source_root=source_root,admission=admission)
    # The original scope, source, native images and ten-smoke owner have all
    # completed their fresh postchecks before the final fragment is published.
    publish_campaign_fragment(path,fragment)
    return path

def _finalize_held_scope(
    held, output_dir: Path, *, qualification_campaign_id: str, source_root: Path, admission,
) -> Path:
    """Publish one report over all registered attempts plus one complete fault/leakage campaign."""

    require_external_output(output_dir, source_root)
    scope_path=held.scope_path
    report=qualify_benchmark_scope(held)
    accounting,plans=held.result['accounting'],held.plans
    scope_raw,packets=held.scope_raw,held.packets
    selected = next((index for index, packet in enumerate(packets)
                     if packet["campaign_id"] == qualification_campaign_id), None)
    if selected is None:
        raise RunnerError("qualification campaign is not registered in this scope")
    plan = plans[selected]
    campaign_root = scope_path.parent / "campaigns" / qualification_campaign_id
    closure = strict_json_loads(packets[selected]["closure"].decode("utf-8"), "qualification closure")
    if closure["reason"] != "completed":
        raise RunnerError("fault/leakage qualification requires a fully completed registered campaign")
    source_index_path = campaign_root / "campaign-artifacts.json"
    source_index_binding = file_binding(source_index_path)
    source_index = read_bound_json_file(source_index_path, source_index_binding, "completed campaign artifacts")
    if (source_index.get("version") != VERSION or source_index.get("protocol") != PROTOCOL
            or source_index.get("commit") != plan["commit"] or source_index.get("real_process_campaign_complete") is not True
            or source_index.get("publication_evidence") is not False or source_index.get("publication_root") != "publication"
            or not isinstance(source_index.get("artifacts"), list)):
        raise RunnerError("qualification campaign artifact index is invalid")
    if any(other["requirements"]["bootstrap_iterations"] != plan["requirements"]["bootstrap_iterations"] for other in plans):
        raise RunnerError("registered campaigns disagree on the frozen statistical policy")
    verify_source_checkout(source_root, plan["commit"])
    fresh_private_directory(output_dir)
    previous_umask = os.umask(0o077)
    try:
        publication = output_dir / "publication"
        fresh_private_directory(publication)
        artifacts = []
        seen = set()
        for artifact in source_index["artifacts"]:
            exact_fields(artifact, {"kind", "path", "sha256", "bytes"}, "completed campaign artifact")
            relative = safe_relative_path(artifact["path"], "campaign artifact path")
            if relative in seen:
                raise RunnerError("completed campaign repeats an artifact locator")
            seen.add(relative)
            if artifact["kind"] in {"benchmark_raw", "benchmark_report", "benchmark_scope", "benchmark_accounting_record", "benchmark_accounting_report", "leakage_report"} or relative.as_posix() == "raw/benchmarks.csv":
                continue
            source = regular_file_under(campaign_root / "publication", relative, "campaign artifact")
            target = publication.joinpath(*relative.parts)
            copy_bound_file(source, target, expected={key: artifact[key] for key in ("sha256", "bytes")})
            artifacts.append(dict(artifact))
        accounting_artifacts, archived_accounting, rows = archive_benchmark_scope(held, publication)
        if archived_accounting != accounting:
            raise RunnerError("registered accounting changed during finalization")
        artifacts.extend(accounting_artifacts)
        raw_path = publication / "raw" / "benchmarks.jsonl"
        write_jsonl(raw_path, rows)
        artifacts.append({"kind": "benchmark_raw", **file_binding(raw_path, relative_to=publication)})
        csv_path = publication / "raw" / "benchmarks.csv"
        write_benchmark_csv(csv_path, rows)
        artifacts.append({"kind": "operator_log", **file_binding(csv_path, relative_to=publication)})
        report = benchmark_report.build_report(held, plan["requirements"]["bootstrap_iterations"])
        if report["accounting"] != accounting:
            raise RunnerError("benchmark report differs from independently reduced accounting")
        regressions = []
        if plan["benchmark_baseline"] is not None:
            baseline_record = plan["benchmark_baseline"]
            baseline_path = regular_file_under(campaign_root, safe_relative_path(baseline_record["path"], "baseline"), "baseline")
            baseline = validate_benchmark_baseline(read_bound_json_file(baseline_path,
                {key: baseline_record[key] for key in ("sha256", "bytes")}, "baseline"), "baseline")
            regressions = benchmark_report.compare_baseline(report, baseline)
        report.update(regressions=regressions, passed=not regressions)
        report_path = publication / "reports" / "benchmark-report-v1.json"
        write_json(report_path, report)
        artifacts.append({"kind": "benchmark_report", **file_binding(report_path, relative_to=publication)})
        if regressions:
            raise RunnerError("registered benchmark scope exceeds its frozen regression baseline")
        artifacts.append(audit_finalized_scope_surfaces(publication, artifacts, commit=plan["commit"]))
        artifacts.sort(key=lambda item: item["path"])
        validate_publication_fragment(publication, artifacts, commit=plan["commit"], admission=admission)
        if file_binding(source_index_path) != source_index_binding:
            raise RunnerError("registered inputs changed during final publication validation")
        held.validate()
        verify_source_checkout(source_root, plan["commit"])
        fragment = {**source_index, "artifacts": artifacts, "benchmark_scope": accounting["scope"],
                    "qualification_campaign_id": qualification_campaign_id,
                    "reason": "Complete registered benchmark scope with an explicitly bound passing fault/leakage campaign; independent release gates remain required."}
        path = output_dir / "release-artifact-fragment-v1.json"
        return path, fragment
    except BaseException as error:
        private_record(output_dir / "failure.json", {"version": VERSION, "protocol": PROTOCOL,
            "scope_sha256": hashlib.sha256(scope_raw).hexdigest(), "qualification_campaign_id": qualification_campaign_id,
            "passed": False, "error": str(error) or type(error).__name__, "finished_ns": time.time_ns()})
        raise
    finally:
        os.umask(previous_umask)



def validate_campaign_timeout(
    jobs: Sequence[Mapping[str, Any]], timeout_seconds: int
) -> None:
    """Reject a per-job deadline shorter than a job's protocol-time floor."""

    if timeout_seconds <= 0:
        raise RunnerError("harness timeout must be positive")
    if any(job.get("kind") == "fault" for job in jobs) and (
        timeout_seconds < FAULT_HARNESS_PROTOCOL_FLOOR_SECONDS
    ):
        raise RunnerError(
            "fault harness timeout is shorter than its mandatory nonfinalized-expiry "
            f"protocol floor ({FAULT_HARNESS_PROTOCOL_FLOOR_SECONDS} seconds)"
        )


def parse_seeds(value: str) -> tuple[int, ...]:
    """Parse comma-separated canonical campaign seeds."""

    try:
        seeds = tuple(int(item, 10) for item in value.split(",") if item != "")
    except ValueError as error:
        raise argparse.ArgumentTypeError(
            "seeds must be comma-separated integers"
        ) from error
    try:
        return verify_seed_policy(seeds)
    except RunnerError as error:
        raise argparse.ArgumentTypeError(str(error)) from error


def parse_args(argv: Sequence[str]) -> argparse.Namespace:
    """Parse the two-phase runner CLI."""

    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)
    plan = subparsers.add_parser(
        "plan", help="freeze non-evidence campaign scaffolding"
    )
    plan.add_argument("--output-dir", required=True, type=Path)
    plan.add_argument("--source-root", required=True, type=Path)
    plan.add_argument("--commit", required=True)
    plan.add_argument("--harness", required=True, type=Path)
    plan.add_argument("--hardware-description", required=True, type=Path)
    plan.add_argument(
        "--seeds",
        type=parse_seeds,
        default=tuple(range(MIN_FAULT_SEEDS)),
        help="sorted unique comma-separated integers (minimum ten)",
    )
    plan.add_argument("--timeout-seconds", type=int, default=DEFAULT_HARNESS_TIMEOUT_SECONDS)
    plan.add_argument("--warmups", type=int, default=MIN_WARMUPS)
    plan.add_argument("--measured", type=int, default=MIN_MEASURED)
    plan.add_argument(
        "--bootstrap-iterations", type=int, default=DEFAULT_BOOTSTRAP_ITERATIONS
    )
    plan.add_argument(
        "--benchmark-baseline",
        type=Path,
        help="optional passing V1 report for post-initial-release regression gates",
    )

    register = subparsers.add_parser("register-scope", help="freeze the complete named campaign denominator")
    register.add_argument("--output", type=Path, required=True)
    register.add_argument("--source-root", type=Path, required=True)
    register.add_argument("--campaign", action="append", required=True, metavar="ID=PLAN")
    finalize = subparsers.add_parser("finalize-scope", help="validate and aggregate all registered campaigns")
    finalize.add_argument("--scope", type=Path, required=True)
    finalize.add_argument("--output-dir", type=Path, required=True)
    finalize.add_argument("--qualification-campaign-id", required=True)
    finalize.add_argument("--source-root", type=Path, required=True)
    close = subparsers.add_parser("close-unstarted", help="exclusively close a registered campaign never launched")
    close.add_argument("--scope", type=Path, required=True)
    close.add_argument("--plan", type=Path, required=True)
    close.add_argument("--campaign-id", required=True)
    close.add_argument("--source-root", type=Path, required=True)
    close.add_argument("--harness",type=Path,required=True)
    close.add_argument("--smoke-campaign",type=Path,required=True)
    close.add_argument("--worker",type=Path,required=True)
    close.add_argument("--validator",type=Path,required=True)
    accounting = subparsers.add_parser("account-scope", help="derive complete retained attempt counts without release qualification")
    accounting.add_argument("--scope", type=Path, required=True)
    accounting.add_argument("--output", type=Path, required=True)
    accounting.add_argument("--source-root", type=Path, required=True)
    execute = subparsers.add_parser("execute", help="run every frozen real-process job")
    execute.add_argument("--plan", required=True, type=Path)
    execute.add_argument("--output-dir", required=True, type=Path)
    execute.add_argument("--source-root", required=True, type=Path)
    execute.add_argument("--harness", required=True, type=Path)
    execute.add_argument(
        "--smoke-campaign", required=True, type=Path,
        help="retained ten-run N=3 smoke campaign at the exact signed plan commit",
    )
    execute.add_argument("--scope", required=True, type=Path)
    execute.add_argument("--campaign-id", required=True)
    execute.add_argument("--worker",type=Path,required=True)
    execute.add_argument("--validator",type=Path,required=True)
    for owner in (finalize,accounting):
        for name in ('plan-harness','smoke-campaign','worker','validator'):
            owner.add_argument('--'+name,required=True,type=Path)
    return parser.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    """Run the release experiment planner or executor."""

    args = parse_args(sys.argv[1:] if argv is None else argv)
    import private_settlement_campaign_execution as campaign_execution
    try:
        if args.command == "plan":
            result = create_plan(
                args.output_dir,
                source_root=args.source_root,
                commit=args.commit,
                harness=args.harness,
                hardware_description=args.hardware_description,
                seeds=args.seeds,
                warmups=args.warmups,
                measured=args.measured,
                bootstrap_iterations=args.bootstrap_iterations,
                benchmark_baseline=args.benchmark_baseline,
                timeout_seconds=args.timeout_seconds,
            )
        elif args.command == "register-scope":
            campaigns: dict[str, Path] = {}
            for value in args.campaign:
                name, separator, path = value.partition("=")
                if not separator or not path or name in campaigns:
                    raise RunnerError("campaign arguments must be unique ID=PLAN pairs")
                campaigns[name] = Path(path)
            result = register_benchmark_scope(args.output, source_root=args.source_root, campaign_plans=campaigns)
        elif args.command == "finalize-scope":
            result = finalize_registered_scope(args.scope, args.output_dir, qualification_campaign_id=args.qualification_campaign_id, source_root=args.source_root, plan_harness=args.plan_harness,smoke_campaign=args.smoke_campaign,worker_path=args.worker,validator_path=args.validator)
        elif args.command == "close-unstarted":
            result = close_unstarted_campaign(args.scope,campaign_id=args.campaign_id,plan_path=args.plan,source_root=args.source_root,
                harness=args.harness,smoke_campaign=args.smoke_campaign,worker_path=args.worker,validator_path=args.validator)
        elif args.command == "account-scope":
            result = write_benchmark_scope_accounting(args.scope,args.output,source_root=args.source_root,plan_harness=args.plan_harness,smoke_campaign=args.smoke_campaign,worker_path=args.worker,validator_path=args.validator)
        else:
            result = execute_plan(
                args.plan,
                args.output_dir,
                source_root=args.source_root,
                harness=args.harness,
                smoke_campaign=args.smoke_campaign,
                scope_path=args.scope,
                campaign_id=args.campaign_id,
                worker_path=args.worker,validator_path=args.validator,
            )
    except campaign_execution.CampaignExecutionIncomplete as error:
        # execute_plan has already physically drained every retained owner.
        # The original cause and evidence remain controlled; no payload dump.
        print(f"private-settlement campaign incomplete: {type(error.owner.error).__name__}", file=sys.stderr)
        return 2
    except (
        RunnerError,
        OSError,
        json.JSONDecodeError,
        fault_report.FaultEvidenceError,
        benchmark_report.EvidenceError,
        leakage_audit.AuditInputError,
        release_evidence.EvidenceError,
        attempt_accounting.AccountingError,
    ) as error:
        print(f"private-settlement release runner error: {error}", file=sys.stderr)
        return 2
    print(result)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
