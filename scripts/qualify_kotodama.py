#!/usr/bin/env python3
"""Run the paid Kotodama, production Core and real-validator acceptance cases.

Requires Python 3.11+, the repository Rust and Lean toolchains and local networking.
Keep the evidence directory and both target directories outside the source tree.
Tests run against binaries built with the native bundle’s deploy profile. This gate covers the named
scenarios only. It does not attest signing, packaging or hardware parity.
"""
from __future__ import annotations

import argparse
from concurrent.futures import ThreadPoolExecutor, as_completed
from decimal import Decimal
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
             "-p kotodama_lang -p kotodama_toolchain "
             "--features iroha_core/iroha-core-tests,iroha_core/dev-tools --lib --bin koto "
             "--test iroha_core_group_03 --test core_api --test sumeragi --no-run")
SCENARIOS = {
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
        "network::contract_events::kotodama_settlement::",
        "network::contract_events::actual_", "network::nexus_receipts::", "network::fees::",
        "executor::root_fees::tests::", "dispatched_call_contract_", "call_contract_syscall_rolls_back_",
        "typed_contract_call_",
    ),
    "iroha_core_group_03": ("kotodama_", "ivm_corehost_", "ivm_manifest_abi_reject::",
                            "ivm_syscall_policy::", "ivm_pointer_abi_"),
    "core_api": (
        "threshold_escrow::settlement::", "threshold_escrow::threshold_escrow_",
        "contracts::contract_v1_executes_and_survives_four_peer_native_finality_restart",
        "contracts::contract_v1_genesis_registered_artifact_executes_and_survives_four_peer_native_finality_restart",
        "contracts::contract_owner_lifecycle_cas_and_transfer_converge_on_four_peers",
        "contracts::dynamic_and_helper_hidden_contract_writes_serialize_on_four_peers",
        "contracts::typed_core_query_pagination_is_deterministic_on_four_peers",
        "contracts::ivm_proved::four_validator_ivm_proved_rejects_unavailable_execution_and_preserves_state",
    ),
    "sumeragi": ("four_validators_commit_a_transaction", "validators_restart_one_and_all",
                 "a_crashed_leader_is_replaced"),
}
GAS_LIMIT = 10_000_000
PAID = "threshold_escrow::settlement::paid_progress_and_escrow_settle_on_four_validators"
CHARGES = [("hajimari", "Applied"), ("tick", "Applied"), ("tick", "Applied"),
           ("tick", "Rejected"), ("open_escrow", "Applied"), ("deposit", "Applied"),
           ("release_if_ready", "Applied"), ("release_if_ready", "Rejected")]


def digest(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def sources() -> str:
    """Hash tracked and new source files, including dirty content and names."""
    names = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z", "--",
         "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo", "crates", "integration_tests",
         "formal/lean", "vendor", "scripts/qualify_kotodama.py"], cwd=ROOT,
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
        if entry["success"] != "model" or entry["nontrivial_ensures"] < 1:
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
            or not re.fullmatch("[0-9a-f]{64}", subject["image_hash"])):
        raise ValueError("missing verified Drain image")
    validate_driver_units(document)
    checks = {row["name"]: row for row in document["checkers"]}
    if (set(checks) != {"kotodama-kernel", "lean", "ivm-bytecode", "ivm-return-gas"}
            or len(checks) != len(document["checkers"])
            or any(row["status"] != "checked" for row in checks.values())
            or checks["ivm-bytecode"]["functions"] != {"total": 2, "validated": 2}):
        raise ValueError("incomplete proof or bytecode comparison")
    gas = checks["ivm-return-gas"]
    if (gas["scope"] != "prepared_root_return" or gas["outcomes"] != "normal_return_including_err"
            or gas["limit"] != GAS_LIMIT or not re.fullmatch("[0-9a-f]{64}", gas["schedule_hash"])
            or gas["state_value_codec_base"] != 32 or gas["native_transfer_gas"] != 180
            or sorted(row["name"] for row in gas["entries"]) != ["hajimari", "tick"]
            or any(row["status"] != "checked" or type(row["upper_bound"]) is not int
                   or not 0 < row["upper_bound"] <= GAS_LIMIT
                   for row in gas["entries"])):
        raise ValueError("missing prepared-call return bound")
    return subject["image_hash"]


def iroha_file_hash(path: Path, prefix: bytes = b"") -> str:
    """Match iroha_crypto::Hash::new_from_chunks, including the wire marker."""
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, lambda: hashlib.blake2b(prefix, digest_size=32))
    marked = bytearray(digest.digest())
    marked[-1] |= 1
    return marked.hex()


def prove(koto: Path, output: Path, env: dict[str, str]) -> str:
    project = ROOT / "formal/lean"
    source = ROOT / "integration_tests/tests/threshold_escrow/drain.ko"
    report = output / "driver.proof.json"
    with (output / "proof.log").open("x") as stream:
        for command in [["lake", "build", "Kotodama"], ["lake", "env", "leanchecker", "Kotodama"]]:
            subprocess.run(command, cwd=project, env=env, check=True,
                           stdout=stream, stderr=subprocess.STDOUT)
        subprocess.run(
            [koto, "verify", "--bytecode", "--require-coverage", "--max-ivm-return-gas",
             str(GAS_LIMIT), "--lean", project, "--report", report, source.name],
            cwd=source.parent, env=env, check=True,
            stdout=stream, stderr=subprocess.STDOUT,
        )
    document = json.loads(report.read_text())
    subject = document["subject"]
    # BuildDriver::for_current_executable fingerprints the entire compiler.
    # Different compilers and different specifications can produce the same image.
    if (subject.get("source") != source.name
            or subject.get("source_hash") != iroha_file_hash(source)
            or subject.get("compiler") != iroha_file_hash(koto, b"kotodama-toolchain-v1\0")):
        raise ValueError("Drain proof inputs differ from the selected source or compiler")
    return driver_proof(document)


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
        exits = re.findall(r"^SUMERAGI_CLEAN_EXITS (\d+)$", log, re.M)
        if sorted(exits) != ["4", "4", "9"]:
            raise ValueError("missing validator process closure")
    if name == "core_api":
        images = re.findall(r"^KOTODAMA_DRIVER image_hash=([a-f0-9]{64}) gas_limit=(\d+)$", log, re.M)
        if not driver or images != [(driver, str(GAS_LIMIT))]:
            raise ValueError("deployed driver differs from the proof")
        rows = re.findall(r"^KOTODAMA_SETTLED method=(\w+) tx=([a-f0-9]{64}) height=(\d+) "
                          r"status=(\w+) validators=4 fee=(\d+(?:\.\d+)?) gas=(\d+)$", log, re.M)
        if PAID not in planned or [(r[0], r[3]) for r in rows] != CHARGES:
            raise ValueError("missing authenticated paid call")
        for *_, fee, gas in rows:
            if not 0 < int(gas) < 2**64 or Decimal(fee) != 1 + int(gas) * Decimal("0.00005"):
                raise ValueError("fee inconsistent with certified gas")
        heights = [int(r[2]) for r in rows]
        if len({r[1] for r in rows}) != len(rows) or heights != sorted(set(heights)) or min(heights) <= 1:
            raise ValueError("duplicate or out-of-order paid transaction")
        replay = re.findall(r"^KOTODAMA_REPLAYED method=deposit tx=([a-f0-9]{64}) height=(\d+) "
                            r"tip=(\d+) principal=10 fee=(\d+(?:\.\d+)?)$", log, re.M)
        deposit = next(row for row in rows if row[0] == "deposit")
        if replay != [(deposit[1], deposit[2], rows[-1][2], deposit[4])]:
            raise ValueError("ledger replay must reconcile the exact certified deposit and tip")


def suite(name: str, binary: Path, env: dict[str, str], output: Path,
          driver: str | None = None) -> int:
    cwd = ROOT / ({"iroha_core": "crates/iroha_core", "iroha_core_group_03": "crates/iroha_core",
                   "kotodama_lang": "crates/kotodama_lang", "koto": "crates/kotodama_toolchain",
                   "kotodama_toolchain": "crates/kotodama_toolchain"}
                  .get(name, "integration_tests"))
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
    record = {"passed": False, "sources": sources(), "checks": {}, "failures": [],
              "scope": "local_kotodama_acceptance", "binary_profile": "deploy",
              "signatures_verified": False,
              "test_cargo_config_sha256": digest(args.test_cargo_config) if args.test_cargo_config else None,
              "rustc": subprocess.check_output(["rustc", "-Vv"], cwd=ROOT, text=True).strip()}
    tests = programs(cargo, TEST_ARGS, args.test_target.resolve(), set(SCENARIOS))
    env = dict(os.environ, IROHA_TEST_REQUIRE_NETWORK="1", IROHA_TEST_NETWORK_START_ATTEMPTS="1",
               CARGO_TARGET_DIR=str(args.test_target.resolve()))
    # Match the existing four-validator native genesis construction stack.
    env["RUST_MIN_STACK"] = str(max(int(env.get("RUST_MIN_STACK", "0")), 64 * 1024 * 1024))
    env.pop("RUST_TEST_NOCAPTURE", None)
    programs_used = dict(tests)

    def identities():
        return {name: digest(path) for name, path in programs_used.items()}

    def save():
        (output / "qualification.json").write_text(json.dumps(record, indent=2, sort_keys=True) + "\n")

    def collect(name, pending):
        try:
            record["checks"][name] = pending.result()
        except (ValueError, subprocess.CalledProcessError) as error:
            record["failures"].append(name)
            print(f"{name} failed. {error}", file=sys.stderr, flush=True)
        save()

    if record["sources"] != sources():
        raise ValueError("source changed during test build")
    record["binaries"] = identities()
    # Independent native test processes can run while Cargo finishes the daemon.
    # Run only one network suite at a time, each with one test thread.
    networks = ("core_api", "sumeragi")
    with ThreadPoolExecutor(max_workers=4) as pool:
        native = {pool.submit(suite, name, tests[name], env, output): name
                  for name in SCENARIOS if name not in networks}
        bins = programs(["cargo"], BIN_ARGS, args.bin_target.resolve(), {"iroha3d", "kagami", "koto"})
        for name, path in bins.items():
            programs_used[f"bin/{name}"] = path
            record["binaries"][f"bin/{name}"] = digest(path)
        if record["sources"] != sources():
            raise ValueError("source changed during daemon build")
        network_env = dict(env, TEST_NETWORK_BIN_IROHAD=str(bins["iroha3d"]),
                           KOTO_BIN=str(bins["koto"]), KAGAMI_BIN=str(bins["kagami"]))
        driver = None
        try:
            driver = prove(bins["koto"], output, network_env)
            record["driver_image_hash"] = driver
            record["proof_sha256"] = digest(output / "driver.proof.json")
        except (KeyError, ValueError, subprocess.CalledProcessError) as error:
            record["failures"].append("proof")
            print(f"proof failed. {error}", file=sys.stderr, flush=True)
        for pending in as_completed(native):
            collect(native[pending], pending)
        for name in networks:
            collect(name, pool.submit(suite, name, tests[name], network_env, output, driver))
    if (record["sources"] != sources() or identities() != record["binaries"]
            or (args.test_cargo_config and digest(args.test_cargo_config) != record["test_cargo_config_sha256"])
            or (driver is not None and digest(output / "driver.proof.json") != record["proof_sha256"])):
        record["failures"].append("candidate changed")
    record["passed"] = not record["failures"]
    record["transcripts"] = {p.name: digest(p) for p in output.glob("*.log")}
    save()
    return 0 if record["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
