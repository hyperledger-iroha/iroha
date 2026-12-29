#!/usr/bin/env python3
"""Run the paid Kotodama, production Core and real-validator acceptance cases.

Requires Python 3.11+, the repository Rust and Lean toolchains and local networking.
Keep the evidence directory and both target directories outside the source tree.
Tests run against binaries built with the native bundle’s deploy profile. This gate covers the named
scenarios only. It does not attest signing, packaging or hardware parity.
"""
from __future__ import annotations

import argparse
import binascii
from concurrent.futures import ThreadPoolExecutor, as_completed
from decimal import Decimal
from fractions import Fraction
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
BIN_ARGS = ("build --locked --profile deploy -p irohad -p iroha_kagami -p kotodama_toolchain "
            "--bin iroha3d --bin kagami --bin koto")
TEST_ARGS = ("test --locked --no-fail-fast -p iroha_core -p integration_tests "
             "-p kotodama_lang -p kotodama_toolchain -p ivm "
             "--features iroha_core/iroha-core-tests,iroha_core/dev-tools --lib --bin koto "
             "--test ivm_group_01 --test ivm_group_03 --test ivm_group_04 --test ivm_group_06 "
             "--test iroha_core_group_03 --test core_api --test sumeragi --no-run")
TRANSPORT_HOLD = "observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality"
COUNTER = "contracts::dynamic_and_helper_hidden_contract_writes_serialize_on_four_peers"
# Keep the module filter broad enough to run new probes. Libtest filters match
# substrings, so verify the required full paths independently of discovery.
ORACLE_GAS_TESTS = frozenset(
    "smartcontracts::ivm::host::tests::oracle_gas_tests::" + case for case in (
        "oracle_batch_preflights_the_aggregate_price_before_queueing",
        "oracle_bounded_quotes_match_core_preparation",
        "oracle_lock_open_charges_the_instruction_and_the_full_custody_tlv",
        "oracle_native_reservations_cover_metered_queues_and_refund_the_difference",
        "oracle_ordered_queue_matches_the_lean_threshold_and_net_charge",
        "oracle_reserve_minimum_agrees_with_production_preparation",
        "oracle_sysvar_payload_uses_the_schedule_and_saturates",
    )
)
ORACLE_PROFILE_TESTS = frozenset({
    "executor::oracle_profile_admission_tests::aggregation_tracks_the_current_root_and_never_runs_at_genesis",
    "runtime::catalog::oracle_profile::tests::oracle_host_is_reviewable_but_neither_advertised_nor_selectable",
    "smartcontracts::ivm::profile::tests::oracle_candidate_is_distinct_and_unavailable_for_execution",
    "smartcontracts::ivm::host::oracle_reading::tests::oracle_clocks_follow_the_execution_class_on_a_shared_host",
    "smartcontracts::ivm::host::oracle_reading::tests::oracle_registry_and_native_instruction_prices_agree",
    "smartcontracts::ivm::host::oracle_reading::tests::oracle_view_requires_a_header_and_generic_host_stays_closed",
    "smartcontracts::ivm::host::oracle_reading::tests::reading_follows_registration_history_and_active_version",
    "smartcontracts::ivm::host::oracle_reading::tests::reading_is_refused_without_state_or_with_a_future_event",
    "smartcontracts::ivm::host::tests::authenticated_test_probe_completes_unit_and_preserves_syscall_observation",
    "smartcontracts::ivm::host::tests::authenticated_test_probe_setup_gas_matches_real_root_and_staging_work",
})
IVM_PROVED_REFUSAL = "contracts::ivm_proved::four_validator_ivm_proved_rejects_unavailable_execution_and_preserves_state"
CONTRACT_TESTS = (
    "contracts::contract_v1_executes_and_survives_four_peer_native_finality_restart",
    "contracts::contract_v1_genesis_registered_artifact_executes_and_survives_four_peer_native_finality_restart",
    "contracts::contract_owner_lifecycle_cas_and_transfer_converge_on_four_peers",
    COUNTER,
    "contracts::typed_core_query_pagination_is_deterministic_on_four_peers",
    IVM_PROVED_REFUSAL,
)
SCENARIOS = {
    "ivm": ("schedule_hash_binds_", "oracle_schedule_", "state_scan::tests::",
            "state_map_key_at_", "state_map_path_", "value_record::capture::tests::",
            "value_record::materialize_tests::", "argument_record::tests::",
            "value_utilities::tests::"),
    "ivm_group_01": ("abi_hash_versions::", "abi_policy::", "abi_syscall_list_golden::"),
    "ivm_group_03": ("gas_schedule_hash::",),
    "ivm_group_04": ("kotodama_call_facts::",),
    "ivm_group_06": ("pointer_type_ids_golden::",),
    "kotodama_lang": (
        "verify::tests::progress::", "verify::tests::ledger::",
        "compiler::call_facts::tests::",
        "compiler::tests::declaration_order_does_not_change_the_code_of_a_shared_chain",
        "compiler::tests::an_authority_hint_does_not_outlive_the_caller_that_justified_it",
    ),
    "kotodama_toolchain": (
        "koto_test_driver::tests::a_literal_argument_in_one_file_does_not_replace_a_value_passed_in_another",
    ),
    "koto": ("gas::", "gas_bound_gates_verification_and_publication_on_the_same_image",
             "verify::tests::lean_requires_a_term_for_every_proved_goal",
             "verify::tests::lean_exports_only_certified_goals_of_partial_reports",
             "verify::tests::lean_source_and_bytecode_with_the_same_stem_both_survive",
             "verify::tests::lean_names_are_unique_after_sanitization_and_case_folding",
             "gas_limits_distinguish_normal_return_from_traps_in_verify_and_build"),
    "iroha_core": (
        "oracle_gas_tests::", *sorted(ORACLE_PROFILE_TESTS), "executor::kotodama_settlement::tests::",
        "zk_vote_tally_syscall_", "from_state_hydrates_zk_snapshots", "zk_roots_prepare_reserves_gas_",
        "fixed_context_preflight_matches_canonical_publication",
        "native_event_",
        "subscription_json_distinguishes_document_limit_from_local_refusal",
        "subscription_json_failure_discards_only_the_staged_queue",
        "local_refusal_subscription_usage_arguments_defer",
        "local_refusal_subscription_metadata_readings_defer",
        "subscription_bill_fixed_plan_transfers_and_reschedules",
        "subscription_usage_recording_and_billing_use_nominal_quantities",
        "subscription_plan_metadata_rejects_negative_usage_unit_price",
        "subscription_bill_failed_reschedules_and_records_invoice",
        "subscription_bill_suspends_after_max_failures",
        "setup_snapshot_tests::create_nfts_recipient_prefix_reproduces_the_complete_account_snapshot",
        "pointer_abi_tests::axt_stage_anchored_spend_preserves_exact_signed_wire_in_call_order",
        "pointer_abi_tests::axt_touch_rejects_manifest_prefix_violation_with_context",
        "resolve_account_alias_syscall_",
        "oracle_native_reservations_cover_metered_queues_and_refund_the_difference",
        "get_account_balance_syscall_",
        "oracle_balance_query_matches_the_measured_budget_and_refund",
        "network::contract_events::kotodama_settlement::",
        "network::contract_events::actual_", "network::nexus_receipts::", "network::fees::",
        "executor::root_fees::tests::", "dispatched_call_contract_", "call_contract_syscall_rolls_back_",
        "typed_contract_call_", "nested_call_gas_tests::",
        "nested_view_rollback_preserves_reads_but_discards_writes",
        "nested_call_funding_refuses_without_effects_then_retries",
    ),
    "iroha_core_group_03": ("kotodama_", "ivm_corehost_", "ivm_manifest_abi_reject::",
                            "ivm_syscall_policy::", "ivm_pointer_abi_"),
    "core_api": (
        "threshold_escrow::settlement::", "threshold_escrow::threshold_escrow_",
        *CONTRACT_TESTS,
    ),
    "sumeragi": ("four_validators_commit_a_transaction", "validators_restart_one_and_all",
                 "a_crashed_leader_is_replaced") + ((TRANSPORT_HOLD,) if os.name == "posix" else ()),
}
GAS_LIMIT = 10_000_000
# Cross-check the default non-ZK C10 profile against the reviewed ABI, the
# schedule golden and CompilerSession::policy_fingerprint (production, SORA).
# The integration harness independently emits the values it compiled with.
ABI_V1 = "53704f53d8ca5eef21077f3f678b89dcd3d248a7ad25eb5e33514743dcd72ca5"
SCHEDULE = "46aa31d828ba8b2dbc61017555b36817398bcaed9f417a54b555b927cce6e4cf"
POLICY = "5ce95ee3e65c7f34bef0efe427584b749d5a27b38a9525ffe9133c96deaf354b"
TRANSFER_GAS = 180
CODEC_BASE = 32
MAX_ARGUMENT_RECORD_GAS = 3_465_034
VALUE_UTILITY_BASE = 32
MAX_RETURN_RECORD_BYTES = 1_048_537
# Independent reviewed values, in ivm::gas::prepared::inputs order.
# Verify those values before deriving a digest from the expected schedule.
PREPARED_INPUTS = {
    "native_transfer_gas": TRANSFER_GAS,
    "state_value_codec_base": CODEC_BASE,
    "max_argument_record_gas": MAX_ARGUMENT_RECORD_GAS,
    "value_utility_base": VALUE_UTILITY_BASE,
    "max_return_record_bytes": MAX_RETURN_RECORD_BYTES,
    "heap_start": 1_048_576,
    "heap_max_size": 1_048_576,
    "heap_size": 1_048_576,
    "argument_decode_base": 32,
    "argument_decode_per_byte": 1,
    "tlv_envelope_bytes": 39,
    "max_argument_record_bytes": 1_048_576,
    "max_argument_schema_bytes": 65_536,
    "max_argument_nodes": 256,
    "max_argument_words": 8_192,
    "max_return_words": 8_192,
    "max_entrypoint_list_capacity": 64,
    "max_state_value_nodes": 256,
    "max_state_value_words": 256,
    "max_state_value_schema_bytes": 65_536,
    "max_state_value_record_bytes": 1_048_576,
    "max_state_list_capacity": 64,
    "list_header_words": 2,
    "list_word_bytes": 8,
    "sum_header_words": 1,
    "sum_word_bytes": 8,
    "state_scan_candidates": 64,
    "state_scan_instance_bytes": 1_024,
    "state_scan_schema_bytes": 83_072,
    "state_cursor_bytes": 65_536,
    "max_returned_scan_gas": 2_328_839,
    "max_int_frame_bytes": 108,
    "max_decimal_frame_bytes": 109,
    "max_quantity_frame_bytes": 109,
    "numeric_envelope_overhead": 39,
    "vrf_seed_absent": 24,
    "vrf_seed_present": 56,
    "native_custom_gas": 128,
    "native_register_gas": 200,
    "native_record_read_escrow": 32_768,
    "max_nft_recipients": 256,
    "max_abort_payload_bytes": 65_536,
    "max_merkle_levels": 64,
    "json_result_slack": 16,
    "native_input_slots": 6,
    "numeric_frame_header_bytes": 40,
    "native_unregister_gas": 150,
    "native_set_kv_gas": 64,
    "native_per_byte_json": 1,
    "trigger_registration_surcharge": 50,
    "max_json_bytes": 1_048_576,
}
PAID = "threshold_escrow::settlement::paid_progress_and_escrow_settle_on_four_validators"
# A prefix can still match after one of its obligations disappears. Bind the
# price cases from formal_lean.yml and both contract and escrow suites by name.
REQUIRED_TESTS = {
    "ivm": {
        "gas::prepared::tests::schedule_hash_binds_every_prepared_input_and_its_name",
        "gas::tests::oracle_schedule_binds_prepared_and_measured_inputs",
        "gas::tests::oracle_schedule_binds_each_extra_price_and_limit",
        "gas::tests::oracle_schedule_binds_all_native_rates_and_quote_fields",
        "gas::tests::oracle_schedule_rejects_registry_without_native_prices",
        "core_host::tests::oracle_schedule_json_reservation_and_debit_include_the_prepared_option_size",
        "value_utilities::tests::oracle_schedule_utility_bounds_match_the_prepared_inputs",
    },
    "ivm_group_03": {
        "gas_schedule_hash::candidate_metering_cannot_replace_a_live_schedule",
        "gas_schedule_hash::candidate_classifies_the_read_and_every_changed_quote",
        "gas_schedule_hash::schedule_hash_matches_expected_digest",
        "gas_schedule_hash::schedule_opcode_set_has_no_duplicates",
    },
    "core_api": {
        *CONTRACT_TESTS, PAID,
        "threshold_escrow::threshold_escrow_refunds_when_unresolved",
        "threshold_escrow::threshold_escrow_releases_when_fully_funded",
        "threshold_escrow::settlement::deployed_driver_uses_the_image_checked_for_progress",
        "threshold_escrow::settlement::replay::retained_state::retained_replay_requires_genesis_complete_success_and_exact_state_height",
    },
    "iroha_core": ORACLE_GAS_TESTS | ORACLE_PROFILE_TESTS,
    "sumeragi": set(SCENARIOS["sumeragi"]),
}
CHARGES = [("hajimari", "Applied"), ("tick", "Applied"), ("tick", "Applied"),
           ("tick", "Rejected"), ("open_escrow", "Applied"), ("deposit", "Applied"),
           ("release_if_ready", "Applied"), ("release_if_ready", "Rejected")]


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def revision() -> str:
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()


# Inputs outside the workspace source roots below. Keep these aligned with
# Cargo dep-info for deploy and the contract, Core and network test binaries.
EXTERNAL_SOURCE_INPUTS = (
    "artifacts/poseidon/constants.ron", "codec/rans/tables/rans_seed0.toml",
    "fixtures/oracle", "scripts/contract_tooling/artifact-lock.json",
    # The shipping dependency has its own workspace. Exclude device builds and outputs.
    "experiments/kagemusha-spartan/Cargo.toml", "experiments/kagemusha-spartan/src",
    "experiments/kagemusha-spartan/fixtures/credential-source-vectors.txt",
    # Direct core_api embeds, integration library fixtures and Kotodama test inputs.
    "defaults/executor.to", "fixtures/sorafs_manifest/provider_admission/envelope_v1.to",
    "fixtures/sorafs_manifest/por/challenge_v1.to", "fixtures/sorafs_manifest/por/proof_v1.to",
    "examples/hello/hello.ko", "fixtures/kotodama/entrypoint_argument_record_v1.json",
)


def sources() -> str:
    """Hash tracked and new source files, including dirty content and names."""
    names = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z", "--",
         "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo", "crates", "integration_tests",
         "formal/lean", "vendor", "scripts/qualify_kotodama.py", *EXTERNAL_SOURCE_INPUTS], cwd=ROOT,
    )
    result = hashlib.sha256()
    for name in sorted(set(names.split(b"\0")) - {b""}):
        path = ROOT / os.fsdecode(name)
        if path.is_file():
            result.update(name + b"\0" + bytes.fromhex(digest(path)))
    return result.hexdigest()


def programs(cargo: list[str], args: str, target: Path, required: set[str]) -> dict[str, Path]:
    """Use only executable paths emitted by this successful Cargo invocation."""
    output = subprocess.check_output(
        [*cargo, *args.split(), "--target-dir", target, "--message-format=json-render-diagnostics"],
        cwd=ROOT,
    )
    selection: dict[str, Path] = {}
    for line in output.splitlines():
        message = json.loads(line)
        if message["reason"] != "compiler-artifact" or not message.get("executable"):
            continue
        name = message["target"]["name"]
        if name not in required or message["profile"]["test"] != args.startswith("test "):
            continue
        path = Path(message["executable"]).resolve(strict=True)
        if name in selection or not path.is_relative_to(target):
            raise ValueError(f"ambiguous or foreign executable for {name}")
        if not args.startswith("test "):
            # Cargo honors environmental profile overrides even with --profile deploy.
            # Check what Cargo actually produced, independently of the test graph.
            profile = message["profile"]
            if (args != BIN_ARGS or path.parent.name != "deploy"
                    or message["target"]["kind"] != ["bin"]
                    or profile.get("opt_level") != "3" or profile.get("debug_assertions") is not False):
                raise ValueError(f"{name} lacks the expected optimized deploy profile")
        selection[name] = path
    if required != selection.keys():
        raise ValueError(f"missing executables {sorted(required - selection.keys())}")
    return selection


# This release probe has one fixed driver. Derive its expected work independently
# of the counts and titles asserted in the report. A missing goal can otherwise
# disappear from both the entry counts and the proof totals.
DRAIN_COMPARISONS = (
    "the bytecode returns wherever the source returns",
    "the bytecode returns only where the source returns",
    "the bytecode rejects with the error of the source",
    "the result is the source result",
    "`pending` is left as the source leaves it",
    "the queued ledger effects are those of the source",
)
DRAIN_UNITS = {
    ("progress", "finishes"): (
        ("progress", "unfolded tick decreases pending without going negative"),
        ("driver-return", "tick returns successfully and satisfies modeled commit conditions whenever pending > 0"),
    ),
    ("hajimari", "hajimari"): (("ensures", "pending == 2"), ("invariant", "finishes: pending >= 0")),
    ("kotoage", "tick"): (
        ("arithmetic", "subtraction stays in the `int` domain"),
        ("ensures", "pending == old(pending) - 1"),
        ("invariant", "finishes: pending >= 0"),
        ("progress", "finishes: pending decreases when positive and stays zero"),
    ),
    **{("bytecode", name): tuple(("bytecode", title) for title in DRAIN_COMPARISONS)
       for name in ("hajimari", "tick")},
}
DRAIN_ASSUMPTIONS = [
    "progress `finishes` for rank `pending` assumes a fixed active code selection. While work remains, "
    "authorized `tick` submissions must eventually be scheduled with enough resources "
    "and their effects must eventually settle. Rejections and rollbacks do not count. "
    "Under these assumptions the rank reaches zero within its starting value in settled "
    "driver calls and stays zero",
    "invariants cover fresh deployment only. For replacement, supply --upgrade-from "
    "to check retained state or define a kaizen that establishes the invariants",
    "executable ledger reads use the invocation snapshot. Ledger postconditions project "
    "queued principal effects conditional on successful settlement. Host authorization, "
    "admission fees, network fees, triggers and final settlement need separate checks",
    "the bytecode comparison covers executions that do not run out of gas, memory, stack "
    "or state size, and assumes that every durable scalar exists at the entries other than "
    "`hajimari`",
]


def exact_counts(actual: dict, expected: dict[str, int]) -> bool:
    """Require the exact integer fields, excluding equivalent floats and booleans."""
    return actual == expected and all(type(n) is int for n in actual.values())


def validate_driver_units(document: dict) -> None:
    """Match every Drain claim and certificate summary emitted by the checked process."""
    pending = {("hajimari", "hajimari"): 0, ("kotoage", "tick"): 1}
    for entry in document["entries"]:
        key = (entry["kind"], entry["name"])
        if key not in pending or entry["success"] != "model" or entry.get("implicit_faults") is not True:
            raise ValueError("missing or invalid Drain entry")
        counts = {k: v for k, v in entry.items() if k not in {"name", "kind", "success", "implicit_faults"}}
        if not exact_counts(counts, {
            "requires": pending.pop(key), "ensures": 1, "nontrivial_ensures": 1,
            "invariants": 1, "transitions": 0, "source_obligations": len(DRAIN_UNITS[key]),
            "bytecode_obligations": len(DRAIN_COMPARISONS),
        }):
            raise ValueError("incomplete Drain entry coverage")
    if pending or document.get("assumptions") != DRAIN_ASSUMPTIONS:
        raise ValueError("missing Drain entry or changed proof assumptions")

    remaining = DRAIN_UNITS.copy()
    for unit in document["units"]:
        name = unit["name"]
        claims = remaining.pop((unit["kind"], name), None)
        goals = unit["obligations"]
        if not claims or len(goals) != len(claims):
            raise ValueError("incomplete Drain proof units")
        for index, ((kind, title), goal) in enumerate(zip(claims, goals, strict=True)):
            certificate = goal.get("certificate")
            if (goal.get("id") != f"Drain::{name}/{kind}/{index}"
                    or goal.get("kind") != kind or goal.get("title") != title
                    or goal.get("status") != "proved"
                    or goal.get("counterexample", False) is not None or goal.get("detail", False) is not None
                    or not isinstance(certificate, dict) or set(certificate) != {"nodes", "digest"}
                    or type(certificate["nodes"]) is not int or certificate["nodes"] <= 0
                    or not isinstance(certificate["digest"], str)
                    or not re.fullmatch(r"[0-9a-f]{63}[13579bdf]", certificate["digest"])):
                raise ValueError(f"inconsistent Drain certificate for {name} goal {index}")
    totals = {"proved": sum(map(len, DRAIN_UNITS.values())), "refuted": 0, "unknown": 0, "unsupported": 0}
    if remaining or not exact_counts(document["totals"], totals):
        raise ValueError("inconsistent Drain proof totals")


def driver_proof(document: dict) -> str:
    """Require the strict source, Lean and bytecode checks, plus a scoped return bound."""
    subject = document["subject"]
    if (document["schema"] != "iroha.proof_report.v1" or document["specified"] is not True
            or document["proved"] is not True or subject["require_coverage"] is not True
            or subject.get("kind") != "seiyaku" or subject["name"] != "Drain" or subject["host_profile"] != "iroha.ivm.c10.v1"
            or subject.get("compiler_policy") != POLICY or subject.get("queued_ledger") is not False
            or subject.get("invariant_scope") != "fresh_only"
            or subject.get("imports") != [] or subject.get("callees") != []):
        raise ValueError("missing verified Drain image")
    # --include-artifacts returns the bytes actually checked. The ledger test
    # separately admits its image through the production artifact verifier.
    encoded = subject.get("artifact_hex")
    if not isinstance(encoded, str) or not 96 < len(encoded) <= 2 * (48 + 0x100000):
        raise ValueError("missing or oversized Drain image")
    image = bytes.fromhex(encoded)
    header = b"IVM\0\1\1" + bytes(9) + b"\1" + bytes.fromhex(ABI_V1)
    if (image.hex() != encoded or not image.startswith(header)
            or subject.get("image_hash") != iroha_hash(image)):
        raise ValueError("Drain image differs from its digest or the non-ZK ABI V1 profile")
    validate_driver_units(document)
    checks = {row["name"]: row for row in document["checkers"]}
    if (set(checks) != {"kotodama-kernel", "lean", "ivm-bytecode", "ivm-return-gas"}
            or len(checks) != len(document["checkers"])
            or any(row["status"] != "checked" for row in checks.values())
            or checks["lean"].get("version") != "4.30.0"
            or any(checks[name].get("version") != "1" for name in ("kotodama-kernel", "ivm-bytecode"))
            or not exact_counts(checks["ivm-bytecode"]["functions"], {"total": 2, "validated": 2})):
        raise ValueError("incomplete proof or bytecode comparison")
    gas = checks["ivm-return-gas"]
    fields = {"name", "version", "status", "scope", "outcomes", "limit", "schedule_hash",
              "entries", "detail", "pricing_hash"}
    if (set(gas) != fields | PREPARED_INPUTS.keys()
            or gas["version"] != "1" or gas["detail"] is not None
            or gas["scope"] != "prepared_root_return"
            or gas["outcomes"] != "normal_return_including_err"
            or type(gas["limit"]) is not int or gas["limit"] != GAS_LIMIT
            or gas["schedule_hash"] != SCHEDULE or gas["pricing_hash"] != pricing_hash()
            or any(type(gas[key]) is not int or gas[key] != value
                   for key, value in PREPARED_INPUTS.items())
            or sorted(row["name"] for row in gas["entries"]) != ["hajimari", "tick"]
            or any(set(row) != {"name", "status", "upper_bound", "argument_record_upper_bound"}
                   or row["status"] != "checked" or type(row["upper_bound"]) is not int
                   or not 0 < row["upper_bound"] <= GAS_LIMIT
                   or type(row.get("argument_record_upper_bound")) is not int
                   or row["argument_record_upper_bound"] != 0
                   for row in gas["entries"])):
        raise ValueError("missing prepared-call return bound")
    return subject["image_hash"]


def marked_hash(digest: bytes) -> str:
    """Apply the wire marker used by iroha_crypto::Hash."""
    marked = bytearray(digest)
    marked[-1] |= 1
    return marked.hex()


def iroha_hash(data: bytes) -> str:
    return marked_hash(hashlib.blake2b(data, digest_size=32).digest())


def pricing_hash() -> str:
    """Bind the reviewed prepared-call inputs without changing the installed schedule."""
    inputs = b"".join(name.encode("ascii") + b"\0" + value.to_bytes(8, "little")
                      for name, value in PREPARED_INPUTS.items())
    # Reconstruct the exact decimal scaling table without parsing the Rust source.
    widths = b"".join((10 ** exponent).bit_length().to_bytes(2, "little") for exponent in range(57))
    return iroha_hash(b"kotodama-prepared-pricing-v1\0" + bytes.fromhex(SCHEDULE)
                      + inputs + b"numeric_pow10_bit_lengths\0" + widths)


def driver_graph_hash(source: bytes) -> str:
    """Replay ModuleBuildGraph::fingerprint for the single-file Drain graph."""
    # No companions, imported artifacts, import bindings or locked packages.
    zero = bytes(8)
    fields = (b"drain.ko", source, zero, b"compiled-contract-interfaces", zero, zero, zero)
    return iroha_hash(b"kotodama-source-graph-v1\0" + b"".join(
        len(field).to_bytes(8, "little") + field for field in fields))


def evidence_json(data: bytes):
    """Reject ambiguous evidence, including duplicated keys inside certificates."""
    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise ValueError(f"duplicate evidence key {key}")
            result[key] = value
        return result

    def invalid(value):
        raise ValueError(f"invalid evidence number {value}")

    return json.loads(data, object_pairs_hook=unique, parse_constant=invalid)


def prove(koto: Path, output: Path, env: dict[str, str]) -> tuple[str, str]:
    project = ROOT / "formal/lean"
    source = ROOT / "integration_tests/tests/threshold_escrow/drain.ko"
    report = output / "driver.proof.json"
    if os.path.lexists(report):
        raise ValueError("Drain proof report already exists")
    with (output / "proof.log").open("xb") as stream:
        for command in [["lake", "build", "Kotodama"], ["lake", "env", "leanchecker", "Kotodama"]]:
            subprocess.run(command, cwd=project, env=env, check=True,
                           stdout=stream, stderr=subprocess.STDOUT)
        result = subprocess.run(
            [koto, "verify", "--format", "json", "--bytecode", "--require-coverage", "--include-artifacts", "--max-ivm-return-gas",
             str(GAS_LIMIT), "--lean", project, "--report", report, source.name],
            cwd=source.parent, env=env, stdout=subprocess.PIPE, stderr=stream,
        )
        stream.write(result.stdout)
        result.check_returncode()
    # koto renders the document once for both outputs. Bind the result to this
    # process before trusting even a structurally valid summary in the file.
    if report.is_symlink() or not report.is_file() or report.read_bytes() != result.stdout:
        raise ValueError("Drain proof report differs from the verifier output")
    raw = result.stdout
    document = evidence_json(raw)
    subject = document["subject"]
    # BuildDriver::for_current_executable fingerprints the entire compiler.
    # Different compilers and different specifications can produce the same image.
    with koto.open("rb") as stream:
        compiler = hashlib.file_digest(stream, lambda: hashlib.blake2b(b"kotodama-toolchain-v1\0", digest_size=32))
    data = source.read_bytes()
    if (subject.get("source") != source.name or subject.get("source_hash") != iroha_hash(data)
            or subject.get("graph_hash") != driver_graph_hash(data)
            or subject.get("compiler") != marked_hash(compiler.digest())):
        raise ValueError("Drain proof inputs differ from the selected source or compiler")
    return driver_proof(document), hashlib.sha256(raw).hexdigest()


def manifest_hash(digest: str) -> str:
    """Format a canonical Norito hash literal, including its CRC-16 checksum."""
    literal = f"hash:{digest.upper()}"
    return f"{literal}#{binascii.crc_hqx(literal.encode('ascii'), 0xffff):04X}"


def publication(koto: Path, output: Path, env: dict[str, str], driver: str, proof_sha256: str) -> int:
    """Publish at the tightest reported limit, then refuse a smaller limit on the same cache."""
    raw = (output / "driver.proof.json").read_bytes()
    document = evidence_json(raw)
    if hashlib.sha256(raw).hexdigest() != proof_sha256 or driver_proof(document) != driver:
        raise ValueError("Drain proof changed before publication")
    price = next(c for c in document["checkers"] if c["name"] == "ivm-return-gas")
    maximum = max(e["upper_bound"] for e in price["entries"])
    for name, limit in (("published", maximum), ("refused", maximum - 1)):
        image = output / f"{name}.to"
        manifest = output / f"{name}.manifest.json"
        result = subprocess.run(
            [koto, "build", "--format", "json", "--require-coverage",
             "--max-ivm-return-gas", str(limit), "--target-dir", output / "build-cache",
             "--out", image, "--manifest-out", manifest, "drain.ko"],
            cwd=ROOT / "integration_tests/tests/threshold_escrow", env=env,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
        (output / f"{name}.log").write_bytes(result.stdout)
        if name == "published":
            if (result.returncode or not image.is_file() or not manifest.is_file()
                    or image.is_symlink() or manifest.is_symlink()):
                raise ValueError("missing regular Drain publication outputs")
            image_bytes = image.read_bytes()
            if image_bytes.hex() != document["subject"]["artifact_hex"]:
                raise ValueError("published Drain differs from the checked bytes")
            # contract_code_hash and the proof report's raw image hash have
            # different domains. Bind both to the entire checked image.
            code = iroha_hash(b"iroha:ivm:contract-artifact:v1\0" + image_bytes)
            published = evidence_json(manifest.read_bytes())
            if (not isinstance(published, dict) or published.get("seiyaku_name") != "Drain"
                    or published.get("code_hash") != manifest_hash(code)
                    or published.get("abi_hash") != manifest_hash(ABI_V1)
                    or type(published.get("features_bitmap")) is not int or published["features_bitmap"] != 0):
                raise ValueError("published Drain manifest differs from the checked image or ABI")
        else:
            if result.returncode != 8 or os.path.lexists(image) or os.path.lexists(manifest):
                raise ValueError("under-budget Drain publication was not refused cleanly")
            errors = evidence_json(result.stdout)
            if (not isinstance(errors, list) or len(errors) != 1
                    or errors[0].get("code") != "E_GAS_BOUND"
                    or "A normal-return bound excludes traps and peak reservations."
                    not in errors[0].get("help", "")):
                raise ValueError("missing or incorrect gas-bound diagnostic")
    return maximum


def captured_output(log: str, owner: str) -> str:
    """Read one libtest capture, excluding the closing list of passed tests."""
    sections = re.split(r"^successes:$", log, flags=re.M)
    if len(sections) != 3:
        raise ValueError("missing or ambiguous libtest output")
    blocks = re.split(r"^---- (.+) stdout ----$", sections[1], flags=re.M)
    matches = [text for name, text in zip(blocks[1::2], blocks[2::2], strict=True) if name == owner]
    if len(matches) != 1:
        raise ValueError(f"missing or duplicate output for {owner}")
    return matches[0]


def validate_counter(planned: set[str], log: str, paid_ids: set[str]) -> None:
    """Require both finalized pairs in this test's own libtest output."""
    captured = captured_output(log, COUNTER)
    if COUNTER not in planned or log.count("KOTODAMA_COUNTER") != 2:
        raise ValueError("missing or duplicate counter evidence")
    tx = r"([a-f0-9]{63}[13579bdf])"
    pairs = re.findall(r"^KOTODAMA_COUNTER height=([1-9][0-9]{0,19}) "
                       rf"alice={tx} bob={tx} keys=([0-9]+,[0-9]+) values=([0-9]+,[0-9]+) validators=4$",
                       captured, re.M)
    if [(row[3], row[4]) for row in pairs] != [("7,7", "8,8"), ("8,9", "11,13")]:
        raise ValueError("missing ordered shared and disjoint counter results")
    ids = {txid for row in pairs for txid in row[1:3]}
    if len(ids) != 4 or ids & paid_ids or not 1 < int(pairs[0][0]) < int(pairs[1][0]) < 2**64:
        raise ValueError("reused counter transaction or invalid block order")


def validate(name: str, planned: set[str], log: str, driver: str | None = None) -> int:
    """Require every selected observation and return libtest's filtered count."""
    # The logger may write to stderr between the test name and its "ok".
    # --show-output ends with a separate list of every successful test.
    _, marker, closing = log.rpartition("\nsuccesses:\n")
    names, _, summary = closing.partition("\n\ntest result: ")
    observed = names.splitlines()
    result = re.fullmatch(
        rf"ok\. {len(planned)} passed; 0 failed; 0 ignored; 0 measured; "
        r"(0|[1-9][0-9]*) filtered out; finished in [0-9]+(?:\.[0-9]+)?s", summary.strip())
    if (not planned or not marker or len(observed) != len(planned)
            or set(observed) != {f"    {test}" for test in planned} or not result):
        raise ValueError(f"{name} did not pass every selected test")
    if "skipping network startup" in log or "sandboxed network restriction" in log:
        raise ValueError("network startup was skipped")
    if name == "iroha_core" and (missing := ORACLE_GAS_TESTS - planned):
        raise ValueError(f"missing required Oracle gas tests: {sorted(missing)}")
    if name == "iroha_core" and (missing := ORACLE_PROFILE_TESTS - planned):
        raise ValueError(f"missing required Oracle profile tests: {sorted(missing)}")
    if name == "sumeragi":
        # The restart case boots one validator twice more and the other three
        # once more. A clean exit from a different network cannot replace it.
        boots = {"four_validators_commit_a_transaction": 4,
                 "validators_restart_one_and_all": 9,
                 "a_crashed_leader_is_replaced": 4}
        if log.count("SUMERAGI_CLEAN_EXITS") != len(boots):
            raise ValueError("missing or duplicate validator process closure")
        for test, count in boots.items():
            exits = re.findall(r"^SUMERAGI_CLEAN_EXITS\b.*$", captured_output(log, test), re.M)
            if test not in planned or exits != [f"SUMERAGI_CLEAN_EXITS {count}"]:
                raise ValueError(f"missing validator process closure for {test}")
        if TRANSPORT_HOLD in planned or os.name == "posix":
            captured = captured_output(log, TRANSPORT_HOLD)
            number = r"([1-9][0-9]{0,19})"
            held = re.findall(rf"^RS16_TRANSPORT_HOLD height={number} held_ms={number} observer_pid={number} "
                              rf"admitted_rows={number} audit_lines={number}$", captured, re.M)
            closed = re.findall(r"^RS16_TRANSPORT_HOLD_CLEAN_EXITS\b.*$", captured, re.M)
            if (TRANSPORT_HOLD not in planned or len(held) != 1
                    or log.count("RS16_TRANSPORT_HOLD") != 2
                    or closed != ["RS16_TRANSPORT_HOLD_CLEAN_EXITS 5"]):
                raise ValueError("missing delayed observer or process closure")
            height, duration, pid, rows, audit = map(int, held[0])
            # The original 60-second deadline spans hold, release and the
            # final audit. Each admitted row needs its own line in addition
            # to the unique custody completion and the application record.
            if not (3 <= height < 2**64 and 1000 <= duration < 60_000 and pid < 2**32
                    and rows + 2 <= audit < 2**64):
                raise ValueError("incomplete delayed observer evidence")
        elif "RS16_TRANSPORT_HOLD" in log:
            raise ValueError("unexpected delayed observer evidence")
    if name == "core_api":
        paid = captured_output(log, PAID)
        for tag in ("KOTODAMA_PROFILE", "KOTODAMA_DRIVER", "KOTODAMA_SETTLED", "KOTODAMA_REPLAYED"):
            if log.count(tag) != paid.count(tag):
                raise ValueError(f"{tag} outside the paid fixture")
        profiles = re.findall(r"^KOTODAMA_PROFILE\b.*$", paid, re.M)
        if profiles != [f"KOTODAMA_PROFILE abi={ABI_V1} schedule={SCHEDULE} policy={POLICY} "
                        f"transfer={TRANSFER_GAS} codec={CODEC_BASE} arguments={MAX_ARGUMENT_RECORD_GAS} "
                        f"utility={VALUE_UTILITY_BASE} return_bytes={MAX_RETURN_RECORD_BYTES} "
                        f"pricing={pricing_hash()}"]:
            raise ValueError("integration profile differs from the checked compiler and gas policy")
        images = re.findall(r"^KOTODAMA_DRIVER image_hash=([a-f0-9]{64}) gas_limit=(\d+)$", paid, re.M)
        if (not driver or images != [(driver, str(GAS_LIMIT))]
                or len(re.findall(r"^KOTODAMA_DRIVER\b", paid, re.M)) != 1):
            raise ValueError("deployed driver differs from the proof")
        if PAID not in planned:
            raise ValueError("missing paid fixture")
        validate_counter(planned, log, validate_escrow(log, paid))
    return int(result[1])


def validate_escrow(log: str, paid: str) -> set[str]:
    """Reconcile both paid networks, including each restart and stopped validator."""
    # The single-use escrow cannot both release and refund. Require a fresh genesis
    # and distinct signed calls, retaining the original eight-call release history.
    refunds = [("open_escrow", "Applied"), ("deposit", "Applied"),
               ("refund", "Applied"), ("refund", "Rejected")]
    flows = [("KOTODAMA", CHARGES, "10"), ("ESCROW_REFUND", refunds, "3")]
    expected = ["KOTODAMA_PROFILE", "KOTODAMA_DRIVER"]
    for prefix, calls, _ in flows:
        settled = prefix + "_SETTLED"
        expected += ([settled] * (len(calls) - 2) + ["ESCROW_RESTART", settled, settled, "ESCROW_RESTART"]
                     + ["ESCROW_STORE"] * 4 + [prefix + "_REPLAYED"] * 3)
    tagged = [line for line in paid.splitlines() if line.startswith(("KOTODAMA_", "ESCROW_"))]
    if ([line.partition(" ")[0] for line in tagged] != expected
            or any(log.count(tag) != expected.count(tag) for tag in set(expected))):
        raise ValueError("misplaced or missing paid calls, recovery evidence or replay")
    marked = r"([a-f0-9]{63}[13579bdf])"
    # Canonical quantities have at most five decimal places under this tariff.
    quantity = r"((?:0|[1-9][0-9]{0,2})(?:\.[0-9]{0,4}[1-9])?)"
    identities: set[str] = set()
    genesis_hashes: set[str] = set()
    remaining = tagged[2:]
    for prefix, calls, amount in flows:
        # Partition by production order so exchanged store or restart records
        # cannot authenticate another fixture, even when their fields match.
        count = len(calls) + 2 + 4 + 3
        flow = "\n".join(remaining[:count])
        remaining = remaining[count:]
        action = calls[-1][0]
        rows = re.findall(rf"^{prefix}_SETTLED method=([a-z_]+) tx={marked} "
                          rf"height=([1-9][0-9]?) status=(Applied|Rejected) validators=4 fee={quantity} "
                          r"gas=([1-9][0-9]{0,7})$", flow, re.M)
        if [(r[0], r[3]) for r in rows] != calls:
            raise ValueError("missing authenticated paid call")
        last = 1
        for _, tx, height, _, fee, gas in rows:
            if tx in identities or not last < int(height) <= 32:  # retained_state::replay_inputs
                raise ValueError("reused transaction or invalid retained height")
            if not 0 < int(gas) <= GAS_LIMIT or Decimal(fee) != 1 + int(gas) * Decimal("0.00005"):
                raise ValueError("fee inconsistent with certified gas")
            identities.add(tx)
            last = int(height)
        deposit, close, retry = rows[-3:]
        tip = retry[2]
        boots = re.findall(rf"^ESCROW_RESTART method={action} genesis={marked} tx={marked} "
                           r"height=([1-9][0-9]?) validators=4 exits=4$", flow, re.M)
        if len(boots) != 2:
            raise ValueError("missing full restarts on funded and terminal escrow")
        genesis = boots[0][0]
        if genesis in genesis_hashes or boots != [(genesis, r[1], r[2]) for r in (deposit, retry)]:
            raise ValueError("restart belongs to another network or paid call")
        genesis_hashes.add(genesis)
        stores = re.findall(rf"^ESCROW_STORE method={action} genesis={genesis} peer={marked} "
                            rf"tip={tip} block={marked} deposit={deposit[1]} close={close[1]} "
                            rf"retry={retry[1]} rows=3 exits=1$", flow, re.M)
        if len(stores) != 4 or len({p for p, _ in stores}) != 4 or len({b for _, b in stores}) != 1:
            raise ValueError("missing or inconsistent stopped validator replay")
        replay = re.findall(rf"^{prefix}_REPLAYED method=([a-z_]+) tx={marked} height=([1-9][0-9]?) "
                            rf"tip=([1-9][0-9]?) principal=([0-9]{{1,2}}) fee={quantity} "
                            rf"limit={quantity} unused={quantity}$", flow, re.M)
        if len(replay) != 3:
            raise ValueError("incomplete escrow replay")
        for receipt, audit in zip((deposit, close, retry), replay, strict=True):
            method, tx, height, status, fee, _ = receipt
            principal = amount if status == "Applied" else "0"
            if audit[:6] != (method, tx, height, tip, principal, fee):
                raise ValueError("replayed payment differs from the certified receipt or tip")
            # Alice already signed the deployment. These direct calls have
            # no first-use record, instruction price, byte price or pipeline fee.
            # The remainder is unused signed capacity. A refund returns principal.
            limit = 1 + GAS_LIMIT * Fraction("0.00005")
            if Fraction(audit[6]) != limit or limit - Fraction(audit[7]) != Fraction(fee):
                raise ValueError("unused fee limit does not reconcile with the burn")
    return identities


def listed_tests(output: str) -> set[str]:
    """Read one complete libtest listing without silently dropping or merging rows."""
    rows = output.splitlines()
    if not rows:
        raise ValueError("missing libtest inventory")
    total = rows.pop()
    if rows and rows[-1] == "":
        rows.pop()
    unit = "test" if len(rows) == 1 else "tests"
    if total != f"{len(rows)} {unit}, 0 benchmarks" or any(
            not re.fullmatch(r"\S+: test", row) for row in rows):
        raise ValueError("invalid libtest inventory")
    tests = {row.removesuffix(": test") for row in rows}
    if len(tests) != len(rows):
        raise ValueError("duplicate libtest case")
    return tests


def validate_execution(planned: set[str], log: str) -> None:
    """Match one serial start and successful outcome to each selected case."""
    progress, marker, captures = log.partition("\nsuccesses:\n")
    unit = "test" if len(planned) == 1 else "tests"
    if (not marker or captures.count("\nsuccesses:\n") != 1
            or re.findall(r"^running .*", progress, re.M) != [f"running {len(planned)} {unit}"]):
        raise ValueError("missing or inconsistent libtest execution header")
    remaining = planned.copy()
    pending = False
    for row in progress.splitlines():
        # Stderr can interleave the start line and its final 'ok'.
        if row.startswith("test "):
            start = re.fullmatch(r"test (\S+) \.\.\. (.*)", row)
            if pending or not start or start[1] not in remaining:
                raise ValueError("invalid or duplicate libtest execution")
            remaining.remove(start[1])
            pending = True
            row = start[2]
        if row == "ok":
            if not pending:
                raise ValueError("unexpected libtest success")
            pending = False
        elif row == "FAILED" or row.startswith("ignored"):
            raise ValueError("unsuccessful libtest execution")
    if pending or remaining:
        raise ValueError("missing libtest executions")


def suite(name: str, binary: Path, env: dict[str, str], output: Path,
          driver: str | None = None) -> int:
    owner = name.partition("_group_")[0]
    if owner == "koto":
        owner = "kotodama_toolchain"
    cwd = ROOT / ("integration_tests" if name in ("core_api", "sumeragi") else f"crates/{owner}")
    selectors = SCENARIOS[name]
    # The IvmProved refusal test requires a mandatory real network, so it is
    # intentionally ignored during ordinary cargo test runs.
    include = ["--include-ignored"] if name == "core_api" else []
    discovery = subprocess.check_output([binary, "--list", *include, *selectors],
                                        env=env, cwd=cwd, text=True)
    planned = listed_tests(discovery)
    for selector in selectors:
        if not any(selector in test for test in planned):
            raise ValueError(f"no test found for {selector}")
    if missing := REQUIRED_TESTS.get(name, set()) - planned:
        raise ValueError(f"missing required {name} tests: {sorted(missing)}")
    inventory = subprocess.check_output([binary, "--list", "--include-ignored"],
                                        env=env, cwd=cwd, text=True)
    all_tests = listed_tests(inventory)
    ignored = subprocess.check_output([binary, "--list", "--ignored"], env=env, cwd=cwd, text=True)
    normally_ignored = listed_tests(ignored)
    # A partial listing could still contain at least one hit for every selector.
    expected = {test for test in all_tests if any(selector in test for selector in selectors)}
    if planned != expected or not normally_ignored <= all_tests:
        raise ValueError(f"{name} changed during discovery")
    if name == "core_api" and IVM_PROVED_REFUSAL not in normally_ignored:
        raise ValueError("IvmProved refusal missing from the normally ignored inventory")
    if not include and planned & normally_ignored:
        raise ValueError(f"{name} selected ignored tests without --include-ignored")
    (output / f"{name}.inventory.json").write_text(json.dumps({
        "selected": sorted(planned), "filtered": sorted(all_tests - planned),
        "normally_ignored": sorted(normally_ignored),
    }, indent=2) + "\n")
    log = output / f"{name}.log"
    print(f"Running {len(planned)} {name} checks", flush=True)
    with log.open("x") as stream:
        subprocess.run([binary, "--show-output", "--test-threads=1", *include, *selectors],
                       env=env, cwd=cwd, stdout=stream, stderr=subprocess.STDOUT, check=True)
    transcript = log.read_text()
    validate_execution(planned, transcript)
    filtered = validate(name, planned, transcript, driver)
    if filtered != len(all_tests - planned):
        raise ValueError(f"{name} reported an inconsistent filtered count")
    return len(planned)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("evidence", type=Path, help="fresh directory for transcripts")
    parser.add_argument("--bin-target", type=Path, required=True)
    parser.add_argument("--test-target", type=Path, required=True)
    parser.add_argument("--test-cargo-config", type=Path, help="apply a Cargo profile override only to the test graph")
    args = parser.parse_args()
    output = args.evidence.resolve()
    output.mkdir(mode=0o700, parents=True, exist_ok=False)
    cargo = ["cargo"]
    if args.test_cargo_config:
        cargo += ["--config", str(args.test_cargo_config.resolve(strict=True))]
    record = {"passed": False, "revision": revision(), "cargo_lock_sha256": digest(ROOT / "Cargo.lock"),
              "sources": sources(), "checks": {}, "failures": [],
              "scope": "local_kotodama_acceptance", "binary_profile": "deploy",
              "observer_transport_hold_selected": TRANSPORT_HOLD in SCENARIOS["sumeragi"],
              "signatures_verified": False,
              "test_cargo_config_sha256": digest(args.test_cargo_config) if args.test_cargo_config else None,
              "rustc": subprocess.check_output(["rustc", "-Vv"], cwd=ROOT, text=True).strip()}
    def save():
        (output / "qualification.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")

    def build(stage, command, arguments, target, required):
        record["stage"] = stage
        save()
        try:
            result = programs(command, arguments, target.resolve(), required)
            if record["revision"] != revision() or record["sources"] != sources():
                raise ValueError(f"source changed during {stage}")
            return result
        except (OSError, ValueError, subprocess.CalledProcessError):
            record["failures"].append(stage)
            save()
            raise

    tests = build("test build", cargo, TEST_ARGS, args.test_target, set(SCENARIOS))
    env = dict(os.environ, IROHA_TEST_REQUIRE_NETWORK="1", IROHA_TEST_NETWORK_START_ATTEMPTS="1",
               CARGO_TARGET_DIR=str(args.test_target.resolve()))
    # Match the existing four-validator native genesis construction stack.
    env["RUST_MIN_STACK"] = str(max(int(env.get("RUST_MIN_STACK", "0")), 64 * 1024 * 1024))
    env.pop("RUST_TEST_NOCAPTURE", None)
    programs_used = dict(tests)

    def identities():
        return {name: digest(path) for name, path in programs_used.items()}

    def collect(name, pending):
        try:
            record["checks"][name] = pending.result()
        except (ValueError, subprocess.CalledProcessError) as error:
            record["failures"].append(name)
            print(f"{name} failed. {error}", file=sys.stderr, flush=True)
        save()

    record["binaries"] = identities()
    # Independent native test processes can run while Cargo finishes the daemon.
    # Run only one network suite at a time, each with one test thread.
    networks = ("core_api", "sumeragi")
    with ThreadPoolExecutor(max_workers=4) as pool:
        native = {pool.submit(suite, name, tests[name], env, output): name
                  for name in SCENARIOS if name not in networks}
        bins = build("daemon build", ["cargo"], BIN_ARGS, args.bin_target, {"iroha3d", "kagami", "koto"})
        for name, path in bins.items():
            programs_used[f"bin/{name}"] = path
            record["binaries"][f"bin/{name}"] = digest(path)
        record["stage"] = "acceptance"
        save()
        network_env = dict(env, TEST_NETWORK_BIN_IROHAD=str(bins["iroha3d"]),
                           KOTO_BIN=str(bins["koto"]), KAGAMI_BIN=str(bins["kagami"]))
        driver = None
        try:
            driver, proof_sha256 = prove(bins["koto"], output, network_env)
            record["driver_image_hash"] = driver
            record["proof_sha256"] = proof_sha256
            record["publication_limit"] = publication(bins["koto"], output, network_env, driver, proof_sha256)
            record["published_sha256"] = digest(output / "published.to")
            record["manifest_sha256"] = digest(output / "published.manifest.json")
        except (KeyError, OSError, ValueError, subprocess.CalledProcessError) as error:
            record["failures"].append("proof")
            print(f"proof failed. {error}", file=sys.stderr, flush=True)
        for pending in as_completed(native):
            collect(native[pending], pending)
        for name in networks:
            collect(name, pool.submit(suite, name, tests[name], network_env, output, driver))
    if (record["revision"] != revision() or record["sources"] != sources()
            or record["cargo_lock_sha256"] != digest(ROOT / "Cargo.lock") or identities() != record["binaries"]
            or (args.test_cargo_config and digest(args.test_cargo_config) != record["test_cargo_config_sha256"])
            or ("proof_sha256" in record and digest(output / "driver.proof.json") != record["proof_sha256"])
            or ("published_sha256" in record and digest(output / "published.to") != record["published_sha256"])
            or ("manifest_sha256" in record and digest(output / "published.manifest.json") != record["manifest_sha256"])):
        record["failures"].append("candidate changed")
    record["passed"] = not record["failures"]
    record["stage"] = "finished"
    record["inventories"] = {p.name: digest(p) for p in output.glob("*.inventory.json")}
    record["transcripts"] = {p.name: digest(p) for p in output.glob("*.log")}
    save()
    return 0 if record["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
