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
             "gas_limits_distinguish_normal_return_from_traps_in_verify_and_build"),
    "iroha_core": (
        "oracle_gas_tests::", "executor::kotodama_settlement::tests::",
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
        "contracts::contract_v1_executes_and_survives_four_peer_native_finality_restart",
        "contracts::contract_v1_genesis_registered_artifact_executes_and_survives_four_peer_native_finality_restart",
        "contracts::contract_owner_lifecycle_cas_and_transfer_converge_on_four_peers",
        COUNTER,
        "contracts::typed_core_query_pagination_is_deterministic_on_four_peers",
        "contracts::ivm_proved::four_validator_ivm_proved_rejects_unavailable_execution_and_preserves_state",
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


def validate_driver_units(document: dict) -> None:
    """Reconcile the source and bytecode coverage with the individual certificates."""
    entries = document["entries"]
    if sorted((e["kind"], e["name"]) for e in entries) != [("hajimari", "hajimari"), ("kotoage", "tick")]:
        raise ValueError("missing Drain entry")
    # Progress is erased from the deployed image. Check both progress goals
    # separately from the per-entry coverage recorded by the compiler.
    counts = {("progress", "finishes"): 2}
    for entry in entries:
        if (entry["success"] != "model" or entry.get("implicit_faults") is not True
                or type(entry["nontrivial_ensures"]) is not int or entry["nontrivial_ensures"] < 1):
            raise ValueError("missing nonvacuous Drain postcondition")
        counts[entry["kind"], entry["name"]] = entry["source_obligations"]
        counts["bytecode", entry["name"]] = entry["bytecode_obligations"]
    units = document["units"]
    if (len(units) != len(counts)
            or any(type(count) is not int or count <= 0 for count in counts.values())
            or {(u["kind"], u["name"]): len(u["obligations"]) for u in units} != counts):
        raise ValueError("incomplete Drain proof units")
    progress = next(u for u in units if u["kind"] == "progress")
    if sorted(o["kind"] for o in progress["obligations"]) != ["driver-return", "progress"]:
        raise ValueError("missing certified descent or driver readiness")
    goals = [goal for unit in units for goal in unit["obligations"]]
    if (len({g["id"] for g in goals}) != len(goals)
            or any(g["status"] != "proved" or not g["certificate"] for g in goals)
            or document["totals"] != {"proved": len(goals), "refuted": 0, "unknown": 0, "unsupported": 0}):
        raise ValueError("inconsistent Drain proof certificates")


def driver_proof(document: dict) -> str:
    """Require the strict source, Lean and bytecode checks, plus a scoped return bound."""
    subject = document["subject"]
    if (document["schema"] != "iroha.proof_report.v1" or document["specified"] is not True
            or document["proved"] is not True or subject["require_coverage"] is not True
            or subject["name"] != "Drain" or subject["host_profile"] != "iroha.ivm.c10.v1"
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
            or checks["ivm-bytecode"]["functions"] != {"total": 2, "validated": 2}):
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
            or any(row["status"] != "checked" or type(row["upper_bound"]) is not int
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
    with (output / "proof.log").open("x") as stream:
        for command in [["lake", "build", "Kotodama"], ["lake", "env", "leanchecker", "Kotodama"]]:
            subprocess.run(command, cwd=project, env=env, check=True,
                           stdout=stream, stderr=subprocess.STDOUT)
        subprocess.run(
            [koto, "verify", "--bytecode", "--require-coverage", "--include-artifacts", "--max-ivm-return-gas",
             str(GAS_LIMIT), "--lean", project, "--report", report, source.name],
            cwd=source.parent, env=env, check=True,
            stdout=stream, stderr=subprocess.STDOUT,
        )
    raw = report.read_bytes()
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


def validate(name: str, planned: set[str], log: str, driver: str | None = None) -> None:
    """A skipped process or missing observation must never count as acceptance."""
    # The logger may write to stderr between the test name and its "ok".
    # --show-output ends with a separate list of every successful test.
    _, marker, closing = log.rpartition("\nsuccesses:\n")
    names, _, summary = closing.partition("\n\ntest result: ")
    observed = names.splitlines()
    if (not planned or not marker or len(observed) != len(planned)
            or set(observed) != {f"    {test}" for test in planned}
            or not re.fullmatch(
                rf"ok\. {len(planned)} passed; 0 failed; 0 ignored; 0 measured; "
                r"\d+ filtered out; finished in [0-9.]+s", summary.strip())):
        raise ValueError(f"{name} did not pass every selected test")
    if "skipping network startup" in log or "sandboxed network restriction" in log:
        raise ValueError("network startup was skipped")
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
            held = re.findall(r"^RS16_TRANSPORT_HOLD height=([0-9]+) held_ms=([0-9]+) observer_pid=([0-9]+) "
                              r"admitted_rows=([0-9]+) audit_lines=([0-9]+)$", captured, re.M)
            closed = re.findall(r"^RS16_TRANSPORT_HOLD_CLEAN_EXITS\b.*$", captured, re.M)
            if (TRANSPORT_HOLD not in planned or len(held) != 1
                    or log.count("RS16_TRANSPORT_HOLD") != 2
                    or closed != ["RS16_TRANSPORT_HOLD_CLEAN_EXITS 5"]):
                raise ValueError("missing delayed observer or process closure")
            height, duration, pid, rows, audit = map(int, held[0])
            if height < 3 or duration < 1000 or min(pid, rows, audit) <= 0:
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
        # The paid fixture emits profile and image, all live calls, then the
        # stopped-store audit. Hash::from_marked_bytes requires an odd low byte.
        markers = re.findall(r"^KOTODAMA_(PROFILE|DRIVER|SETTLED|REPLAYED)\b", paid, re.M)
        if markers != ["PROFILE", "DRIVER"] + ["SETTLED"] * len(CHARGES) + ["REPLAYED"] * 3:
            raise ValueError("paid and replayed observations are out of order")
        # Quantity displays canonical decimal. The fixture's only nonintegral
        # price has scale five, so all fees and residuals have at most five places.
        quantity = r"((?:0|[1-9][0-9]{0,2})(?:\.[0-9]{0,4}[1-9])?)"
        rows = re.findall(r"^KOTODAMA_SETTLED method=(\w+) tx=([a-f0-9]{63}[13579bdf]) "
                          r"height=([1-9][0-9]?) status=(\w+) validators=4 fee=" + quantity
                          + r" gas=([1-9][0-9]{0,7})$", paid, re.M)
        if (PAID not in planned or [(r[0], r[3]) for r in rows] != CHARGES
                or len(re.findall(r"^KOTODAMA_SETTLED\b", paid, re.M)) != len(rows)):
            raise ValueError("missing authenticated paid call")
        for *_, fee, gas in rows:
            if not 0 < int(gas) <= GAS_LIMIT or Decimal(fee) != 1 + int(gas) * Decimal("0.00005"):
                raise ValueError("fee inconsistent with certified gas")
        heights = [int(r[2]) for r in rows]
        if len({r[1] for r in rows}) != len(rows) or heights != sorted(set(heights)) or min(heights) <= 1:
            raise ValueError("duplicate or out-of-order paid transaction")
        validate_counter(planned, log, {r[1] for r in rows})
        if heights[-1] > 32:  # retained_state::replay_inputs
            raise ValueError("escrow tip exceeds the retained replay bound")
        replay = re.findall(r"^KOTODAMA_REPLAYED method=(\w+) tx=([a-f0-9]{64}) height=(\d+) "
                            r"tip=(\d+) principal=(\d+) fee=" + quantity
                            + " limit=" + quantity + " unused=" + quantity + "$", paid, re.M)
        payments = [row for row in rows if row[0] in ("deposit", "release_if_ready")]
        if len(replay) != len(payments) or len(re.findall(r"^KOTODAMA_REPLAYED\b", paid, re.M)) != len(replay):
            raise ValueError("incomplete or unexpected escrow replay")
        for receipt, audit in zip(payments, replay, strict=True):
            method, tx, height, status, fee, _ = receipt
            principal = "10" if status == "Applied" else "0"
            if audit[:6] != (method, tx, height, rows[-1][2], principal, fee):
                raise ValueError("replayed payment differs from the certified receipt or tip")
            # Alice already signed the deployment. These direct calls have
            # no first-use record, instruction price, byte price or pipeline fee.
            # Check Torii's exact recommended cap independently of its remainder.
            limit = 1 + GAS_LIMIT * Fraction("0.00005")
            if Fraction(audit[6]) != limit or limit - Fraction(audit[7]) != Fraction(fee):
                raise ValueError("unused fee limit does not reconcile with the burn")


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
    planned = set(re.findall(r"^(\S+): test$", discovery, re.M))
    for selector in selectors:
        if not any(selector in test for test in planned):
            raise ValueError(f"no test found for {selector}")
    inventory = subprocess.check_output([binary, "--list", "--include-ignored"],
                                        env=env, cwd=cwd, text=True)
    all_tests = set(re.findall(r"^(\S+): test$", inventory, re.M))
    ignored = subprocess.check_output([binary, "--list", "--ignored"], env=env, cwd=cwd, text=True)
    normally_ignored = set(re.findall(r"^(\S+): test$", ignored, re.M))
    if not (planned | normally_ignored) <= all_tests:
        raise ValueError(f"{name} changed during discovery")
    (output / f"{name}.inventory.json").write_text(json.dumps({
        "selected": sorted(planned), "filtered": sorted(all_tests - planned),
        "normally_ignored": sorted(normally_ignored),
    }, indent=2) + "\n")
    log = output / f"{name}.log"
    print(f"Running {len(planned)} {name} checks", flush=True)
    with log.open("x") as stream:
        subprocess.run([binary, "--show-output", "--test-threads=1", *include, *selectors],
                       env=env, cwd=cwd, stdout=stream, stderr=subprocess.STDOUT, check=True)
    validate(name, planned, log.read_text(), driver)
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
