"""Negative controls for the Kotodama qualification evidence checks."""
import hashlib
import json
import os
import re
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from scripts import qualify_kotodama as gate


ABI = "53704f53d8ca5eef21077f3f678b89dcd3d248a7ad25eb5e33514743dcd72ca5"
SCHEDULE = "46aa31d828ba8b2dbc61017555b36817398bcaed9f417a54b555b927cce6e4cf"
PRICING = "8b95958a8e28ade84d985df643c26e888c577480b7fa0f4171ca5002257567e9"
POLICY = "5ce95ee3e65c7f34bef0efe427584b749d5a27b38a9525ffe9133c96deaf354b"
COUNTER = "contracts::dynamic_and_helper_hidden_contract_writes_serialize_on_four_peers"
ARTIFACT = b"IVM\0\1\1" + bytes(9) + b"\1" + bytes.fromhex(ABI) + b"CNTR..."
IMAGE = "9ebe5c87bdb33dd836376b563417f8069722c587d59359a3dfbf0db33605d823"


def proof():
    aspects = [
        "the bytecode returns wherever the source returns",
        "the bytecode returns only where the source returns",
        "the bytecode rejects with the error of the source",
        "the result is the source result",
        "`pending` is left as the source leaves it",
        "the queued ledger effects are those of the source",
    ]

    source = {
        "finishes": ["unfolded tick decreases pending without going negative",
                     "tick returns successfully and satisfies modeled commit conditions whenever pending > 0"],
        "hajimari": ["pending == 2", "finishes: pending >= 0"],
        "tick": ["subtraction stays in the `int` domain", "pending == old(pending) - 1",
                 "finishes: pending >= 0", "finishes: pending decreases when positive and stays zero"],
    }

    def unit(kind, name, *goals):
        return {"kind": kind, "name": name, "obligations": [
            {"id": f"Drain::{name}/{goal}/{index}", "kind": goal, "status": "proved",
             "title": aspects[index] if goal == "bytecode" else source[name][index],
             "counterexample": None, "detail": None,
             "certificate": {"nodes": 3, "digest": "ab" * 32}}
            for index, goal in enumerate(goals)
        ]}

    return {
        "schema": "iroha.proof_report.v1", "specified": True, "proved": True,
        "subject": {"kind": "seiyaku", "name": "Drain", "image_hash": IMAGE, "require_coverage": True,
                    "host_profile": "iroha.ivm.c10.v1", "compiler_policy": POLICY,
                    "queued_ledger": False, "invariant_scope": "fresh_only",
                    "imports": [], "callees": [], "artifact_hex": ARTIFACT.hex()},
        "assumptions": [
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
        ],
        "totals": {"proved": 20, "refuted": 0, "unknown": 0, "unsupported": 0},
        "entries": [{"kind": kind, "name": name, "source_obligations": count,
                     "bytecode_obligations": 6, "success": "model", "nontrivial_ensures": 1,
                     "requires": requires, "ensures": 1, "invariants": 1, "transitions": 0,
                     "implicit_faults": True}
                    for kind, name, count, requires in [("hajimari", "hajimari", 2, 0), ("kotoage", "tick", 4, 1)]],
        "units": [
            unit("progress", "finishes", "progress", "driver-return"),
            unit("hajimari", "hajimari", "ensures", "invariant"),
            unit("kotoage", "tick", "arithmetic", "ensures", "invariant", "progress"),
            unit("bytecode", "hajimari", *(["bytecode"] * 6)),
            unit("bytecode", "tick", *(["bytecode"] * 6)),
        ],
        "checkers": [
            {"name": "lean", "version": "4.30.0", "status": "checked"},
            {"name": "kotodama-kernel", "version": "1", "status": "checked"},
            {"name": "ivm-bytecode", "version": "1", "status": "checked", "functions": {"total": 2, "validated": 2}},
            {
                "name": "ivm-return-gas", "scope": "prepared_root_return", "status": "checked",
                "schedule_hash": SCHEDULE, "pricing_hash": PRICING,
                "version": "1", "detail": None,
                "native_transfer_gas": 180,
                "state_value_codec_base": 32,
                "max_argument_record_gas": 3_465_034,
                "value_utility_base": 32,
                "max_return_record_bytes": 1_048_537,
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
                "limit": gate.GAS_LIMIT, "outcomes": "normal_return_including_err",
                "entries": [{"name": entry, "status": "checked", "upper_bound": gate.GAS_LIMIT,
                             "argument_record_upper_bound": 0}
                            for entry in ["tick", "hajimari"]],
            },
        ],
    }


def listing(*names):
    rows = "".join(f"{name}: test\n" for name in names)
    if rows:
        rows += "\n"
    unit = "test" if len(names) == 1 else "tests"
    return f"{rows}{len(names)} {unit}, 0 benchmarks\n"


def execution(*names):
    unit = "test" if len(names) == 1 else "tests"
    rows = "".join(f"test {name} ... ok\n" for name in names)
    return f"\nrunning {len(names)} {unit}\n{rows}\nsuccesses:\n" + summary(*names)


def summary(*names):
    listed = "\n".join(f"    {name}" for name in names)
    return (f"\nsuccesses:\n{listed}\n\ntest result: ok. {len(names)} passed; 0 failed; "
            "0 ignored; 0 measured; 5 filtered out; finished in 0.01s\n")


def transcript():
    rows = [f"test {COUNTER} ... ok", f"test {gate.PAID} ... ok", f"test {gate.DELAYED} ... ok", "", "successes:", "",
            f"---- {COUNTER} stdout ----",
            f"KOTODAMA_COUNTER height=6 alice={'a1' * 32} bob={'b3' * 32} keys=7,7 values=8,8 validators=4",
            f"KOTODAMA_COUNTER height=11 alice={'c5' * 32} bob={'d7' * 32} keys=8,9 values=11,13 validators=4",
            f"---- {gate.PAID} stdout ----"]
    rows.append(f"KOTODAMA_PROFILE abi={ABI} schedule={SCHEDULE} policy={POLICY} transfer=180 codec=32 "
                f"arguments=3465034 utility=32 return_bytes=1048537 pricing={PRICING}")
    rows.append(f"KOTODAMA_DRIVER image_hash={IMAGE} gas_limit={gate.GAS_LIMIT}")
    for refund in (False, True):
        action = "refund" if refund else "release_if_ready"
        prefix = "ESCROW_REFUND" if refund else "KOTODAMA"
        calls = [("open_escrow", "Applied"), ("deposit", "Applied"), ("refund", "Applied"),
                 ("refund", "Rejected")] if refund else gate.CHARGES
        offset = 100 if refund else 0
        genesis = ("37" if refund else "15") * 32
        heights = (10, 11, 12, 13) if refund else (5, 6, 7, 8, 16, 17, 18, 19)
        for height, (method, status) in zip(heights, calls, strict=True):
            tx = 2 * height + 1 + offset
            rows.append(f"{prefix}_SETTLED method={method} tx={tx:064x} height={height} "
                        f"status={status} validators=4 fee=1.005 gas=100")
            if method == "deposit" or (method == action and status == "Rejected"):
                rows.append(f"ESCROW_RESTART method={action} genesis={genesis} tx={tx:064x} "
                            f"height={height} validators=4 exits=4")
        tip = heights[-1]
        final = 2 * tip + 1 + offset
        for peer in range(4):
            rows.append(f"ESCROW_STORE method={action} genesis={genesis} peer={201 + offset + 2 * peer:064x} "
                        f"tip={tip} block={401 + offset:064x} deposit={final-4:064x} close={final-2:064x} "
                        f"retry={final:064x} rows=3 exits=1")
        for h, method in [(tip-2, "deposit"), (tip-1, action), (tip, action)]:
            amount = 3 if refund else 10
            rows.append(f"{prefix}_REPLAYED method={method} tx={2*h+1+offset:064x} height={h} tip={tip} "
                        f"principal={0 if h == tip else amount} fee=1.005 limit=501 unused=499.995")
    rows.append(f"---- {gate.DELAYED} stdout ----")
    init, tick = f"{601:064x}", f"{603:064x}"
    rows += [f"DELAYED_SETTLED method={m} tx={tx} height={h} status=Applied validators=4 fee=1.005 gas=100"
             for m, tx, h in [("hajimari", init, 5), ("tick", tick, 6)]]
    block = f"block={605:064x} context={607:064x}"
    for i, role in enumerate(["validator"] * 4 + ["observer"]):
        rows.append(f"DELAYED_STORE genesis={609:064x} peer={611+2*i:064x} role={role} tx={tick} "
                    f"{block} fee=1.005 pending=2,1")
    rows.append(f"DELAYED_TICK image={IMAGE} init={init} tx={tick} baseline=5 height=6 {block} "
                f"observer={619:064x} observer_pid=10 held_ms=1000 held_bytes=123 resumed_bytes=124 "
                "pending=2,1 validators=4 observers=1 exits=5")
    return "\n".join(rows) + summary(COUNTER, gate.PAID, gate.DELAYED)


class Qualification(unittest.TestCase):
    def test_external_inputs_and_repository_artifacts_are_release_inputs(self):
        from scripts import check_release_feature_graph as release

        # Compare the two real inventories. Inputs may be files or directories,
        # including Rust modules outside the Cargo workspace's crate sources.
        listed = subprocess.check_output(
            ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z", "--",
             *gate.EXTERNAL_SOURCE_INPUTS],
            cwd=gate.ROOT,
        )
        required = {Path(os.fsdecode(name)) for name in listed.split(b"\0") if name}
        for name in gate.EXTERNAL_SOURCE_INPUTS:
            self.assertTrue(any(path.is_relative_to(name) for path in required), name)

        inventory = gate.ROOT / "scripts/ivm_artifacts.tsv"
        for row in inventory.read_text(encoding="utf-8").splitlines():
            if not row or row.startswith("#"):
                continue
            owner, source, artifact = row.split("\t")
            required.add(Path(artifact))
            if owner.startswith("kotodama-"):
                required.add(Path(source))
        self.assertFalse(required - set(release.trusted_release_surface_paths(gate.ROOT)))

    def test_sources_bind_external_build_and_fixture_inputs(self):
        # Exercise Git's path selection, including new files. No Cargo invocation.
        with TemporaryDirectory() as temp, patch.dict(os.environ, {}, clear=False):
            root = Path(temp).resolve()
            for key in list(os.environ):
                if key.startswith("GIT_"):
                    del os.environ[key]
            os.environ.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=os.devnull,
                              GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.excludesFile",
                              GIT_CONFIG_VALUE_0=os.devnull)
            subprocess.run(["git", "init", "--quiet", "--template="], cwd=root, check=True)
            paths = (
                "Cargo.lock", "crates/iroha_config/src/parameters/user.rs",
                "integration_tests/tests/contracts.rs", "vendor/block-0.1.6/src/lib.rs",
                "artifacts/poseidon/constants.ron", "codec/rans/tables/rans_seed0.toml",
                "defaults/executor.to", "scripts/contract_tooling/artifact-lock.json",
                "fixtures/sorafs_manifest/provider_admission/envelope_v1.to",
                "fixtures/sorafs_manifest/por/challenge_v1.to",
                "fixtures/sorafs_manifest/por/proof_v1.to",
                "fixtures/oracle/feed_config_price_xor_usd.json",
                "fixtures/oracle/report_social_follow.json",
                "fixtures/oracle/observation_twitter_follow.json",
                "fixtures/kotodama/entrypoint_argument_record_v1.json", "examples/hello/hello.ko",
                "configs/soranexus/nexus/genesis.template.json",
                "configs/soranexus/taira/nevo_genesis_overlay.template.json",
                "fixtures/kotodama/private_single_use/cases.rs",
                "fixtures/kotodama/private_single_use/native_v1.tsv",
                "fixtures/kotodama/compact_emission/wide_arguments.ko",
                "fixtures/iso20022/pacs002_fixture.xml",
                "fixtures/poseidon/reader.rs",
                "fixtures/core/frame_identity_observations.v1.json",
                "fixtures/sumeragi/taira-adoption/1.norito",
                "demo/prediction_market.ko",
                "mochi/fixtures/proofs/auction.ko",
                "javascript/iroha_js/test/fixtures/current_rust_contract_artifact.json",
                "python/iroha_python/iroha_python_rs/src/scheduled_lifecycle_supported_pairs.rs",
                "scripts/ivm_artifacts.tsv",
                "specs/runtime_baseline_catalog.json",
                "specs/kotodama_grammar.md",
                "tools/kotodama_linguist/grammar-repo/syntaxes/kotodama.tmLanguage.json",
                "formal/lean/tools/KotodamaNativeQueue.lean",
                "experiments/kagemusha-spartan/Cargo.toml",
                "experiments/kagemusha-spartan/src/lib.rs",
                "experiments/kagemusha-spartan/src/nested/target.rs",
                "experiments/kagemusha-spartan/fixtures/credential-source-vectors.txt",
            )
            for name in paths:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"left")
            expected = hashlib.sha256()
            for name in sorted(paths):
                expected.update(name.encode() + b"\0" + hashlib.sha256(b"left").digest())
            with patch.object(gate, "ROOT", root):
                initial = gate.sources()
                self.assertEqual(initial, expected.hexdigest())
                for name in paths:
                    with self.subTest(name=name):
                        path = root / name
                        path.write_bytes(b"edit")
                        self.assertNotEqual(gate.sources(), initial)
                        path.write_bytes(b"left")
                # The whole Oracle inventory participates. Neighboring output
                # folders and unrelated files do not enter this observation.
                extra = root / "fixtures/oracle/new.json"
                extra.write_bytes(b"left")
                self.assertNotEqual(gate.sources(), initial)
                extra.rename(root / "artifacts/poseidon/scratch.ron")
                (root / "defaults/other.to").write_bytes(b"scratch")
                (root / "fixtures/unrelated.json").write_bytes(b"scratch")
                (root / "experiments/kagemusha-spartan/output").mkdir()
                (root / "experiments/kagemusha-spartan/output/local.bin").write_bytes(b"scratch")
                self.assertEqual(gate.sources(), initial)
                (root / "defaults/executor.to").unlink()
                self.assertNotEqual(gate.sources(), initial)

    def test_every_prepared_price_is_required_and_bound_to_its_name(self):
        checker = proof()["checkers"][-1]
        fields = [key for key in checker if type(checker[key]) is int and key != "limit"]
        self.assertEqual(len(fields), 51)
        for key in fields:
            for change in ("omit", "increase", "boolean"):
                with self.subTest(key=key, change=change):
                    doc = proof()
                    row = doc["checkers"][-1]
                    if change == "omit":
                        del row[key]
                    elif change == "increase":
                        row[key] += 1
                    else:
                        row[key] = True
                    with self.assertRaises(ValueError):
                        gate.driver_proof(doc)
        doc = proof()
        doc["checkers"][-1]["unreviewed_rate"] = 0
        with self.assertRaises(ValueError):
            gate.driver_proof(doc)

    def test_published_and_harness_prices_agree(self):
        self.assertEqual(gate.pricing_hash(), PRICING)
        self.assertEqual(gate.driver_proof(proof()), IMAGE)
        gate.validate("core_api", {COUNTER, gate.PAID, gate.DELAYED}, transcript(), IMAGE)


    def test_publication_checks_exact_bytes_and_rejects_a_cache_hit_under_budget(self):
        for mutation in [None, "image", "leaked", "mismatch", "accepted", "stale advice",
                         "no advice", "seiyaku_name", "code_hash", "abi_hash", "features_bitmap",
                         "duplicate manifest key", "duplicate certificate key",
                         "replace image", "replace manifest", "replace log", "redirect image",
                         "remove manifest", "replace proof", "unsupported", "unpriced tick",
                         "wrong scope", "wrong limit", "wrong bound", "wrong price", "wrong file",
                         "missing message", "wrong phase", "wrong severity", "repeated entry"]:
            with TemporaryDirectory() as temp, self.subTest(mutation=mutation):
                root = Path(temp)
                candidate = proof()
                candidate["checkers"][-1]["entries"][0]["upper_bound"] = 25
                candidate["checkers"][-1]["entries"][1]["upper_bound"] = 17
                report = json.dumps(candidate)
                if mutation == "duplicate certificate key":
                    report = report.replace('"status": "proved"', '"status":"refuted","status":"proved"', 1)
                (root / "driver.proof.json").write_text(report)
                receipt = hashlib.sha256(report.encode()).hexdigest()
                calls = []

                def run(command, **kwargs):
                    limit = command[command.index("--max-ivm-return-gas") + 1]
                    calls.append(limit)
                    image = Path(command[command.index("--out") + 1])
                    manifest = Path(command[command.index("--manifest-out") + 1])
                    if limit == "25":
                        image.write_bytes(b"bad" if mutation == "image" else ARTIFACT)
                        published = {
                            "seiyaku_name": "Drain", "features_bitmap": 0,
                            "code_hash": "hash:C1886586FC19488FC86FEE181AAD25024B7416DE783ECC3F880B54651FF9BD3D#AB55",
                            "abi_hash": f"hash:{ABI.upper()}#10A5",
                        }
                        if mutation in published:
                            published[mutation] = "wrong"
                        payload = json.dumps(published)
                        if mutation == "duplicate manifest key":
                            payload = '{"code_hash":"discarded",' + payload[1:]
                        manifest.write_text(payload)
                        return gate.subprocess.CompletedProcess(command, 0, stdout=b"")
                    if mutation == "leaked":
                        manifest.write_bytes(b"{}")
                    # The refused invocation runs in the same directory after
                    # the successful one. The first outputs must remain intact.
                    if mutation == "replace image":
                        (root / "published.to").write_bytes(b"substituted")
                    if mutation == "replace manifest":
                        (root / "published.manifest.json").write_text("{}")
                    if mutation == "replace log":
                        (root / "published.log").write_bytes(b"new transcript")
                    if mutation == "redirect image":
                        original = root / "published.to"
                        original.rename(root / "elsewhere")
                        original.symlink_to(root / "elsewhere")
                    if mutation == "remove manifest":
                        (root / "published.manifest.json").unlink()
                    if mutation == "replace proof":
                        (root / "driver.proof.json").write_text("{}")
                    header = ("drain.ko\n  prepared IVM net gas on normal return only (including Err, "
                              "excluding traps), excluding input preparation, limit 24")
                    tick = "\n    tick  upper bound 25 exceeds the limit"
                    init = "\n    hajimari  at most 17"
                    message = header + tick + init
                    changes = {
                        "unsupported": header + "\n    unsupported (no compared image)",
                        "unpriced tick": header + "\n    tick  unsupported (no compared image)" + init,
                        "wrong scope": message.replace("net gas on normal return only", "execution gas"),
                        "wrong limit": message.replace("limit 24", "limit 23"),
                        "wrong bound": message.replace("bound 25", "bound 28"),
                        "wrong price": message.replace("at most 17", "at most 18"),
                        "wrong file": message.replace("drain.ko", "other.ko"),
                        "repeated entry": message + tick,
                    }
                    diagnostic = {"code": "E_OTHER" if mutation == "mismatch" else "E_GAS_BOUND",
                                  "phase": "parse" if mutation == "wrong phase" else "artifact",
                                  "severity": "warning" if mutation == "wrong severity" else "error",
                                  "message": changes.get(mutation, message),
                                  "help": "no host or child calls" if mutation == "stale advice"
                                  else "A normal-return bound excludes traps and peak reservations."}
                    if mutation == "missing message":
                        del diagnostic["message"]
                    if mutation == "no advice":
                        del diagnostic["help"]
                    return gate.subprocess.CompletedProcess(command, 0 if mutation == "accepted" else 8,
                                                           stdout=json.dumps([diagnostic]).encode())

                with patch.object(gate.subprocess, "run", side_effect=run):
                    if mutation:
                        with self.assertRaises(ValueError):
                            gate.publication(Path("koto"), root, {}, IMAGE, receipt)
                    else:
                        limit, files = gate.publication(Path("koto"), root, {}, IMAGE, receipt)
                        self.assertEqual(limit, 25)
                        self.assertEqual(files, {name: gate.digest(root / name) for name in (
                            "published.to", "published.manifest.json", "published.log",
                            "refused.log", "driver.proof.json")})
                        self.assertEqual(calls, ["25", "24"])

    def test_publication_refuses_a_different_report_for_the_same_image(self):
        with TemporaryDirectory() as temp, patch.object(gate.subprocess, "run") as build:
            root = Path(temp)
            candidate = proof()
            receipt = hashlib.sha256(json.dumps(candidate).encode()).hexdigest()
            candidate["subject"]["compiler"] = "12" * 32
            (root / "driver.proof.json").write_text(json.dumps(candidate))
            with self.assertRaisesRegex(ValueError, "proof changed"):
                gate.publication(Path("koto"), root, {}, IMAGE, receipt)
            build.assert_not_called()
        for token in (b"NaN", b"Infinity", b"-Infinity"):
            with self.assertRaisesRegex(ValueError, "invalid evidence number"):
                gate.evidence_json(token)

    def test_fixed_context_preflight_is_required(self):
        self.assertIn("fixed_context_preflight_matches_canonical_publication",
                      gate.SCENARIOS["iroha_core"])

    def test_settlement_cases_are_mandatory_at_discovery_and_replay(self):
        modules = {
            "state/output_kotodama_settlement_tests.rs":
                "state::output_capacity::producer::tests::network::contract_events::kotodama_settlement::",
            "executor/kotodama_settlement.rs": "executor::kotodama_settlement::tests::",
        }
        required = set()
        for path, module in modules.items():
            source = gate.ROOT / "crates/iroha_core/src" / path
            cases = re.findall(r"^[ \t]*#\[test\]\s+fn (\w+)\(", source.read_text(encoding="utf-8"), re.M)
            self.assertTrue(cases, path)
            required.update(module + case for case in cases)
        all_cases = gate.REQUIRED_TESTS["iroha_core"] | required
        gate.validate("iroha_core", all_cases, summary(*sorted(all_cases)))
        for case in sorted(required):
            for replacement in (set(), {case + "_other"}, {"other::" + case}):
                changed = (all_cases - {case}) | replacement
                with self.subTest(case=case, replacement=replacement):
                    with self.assertRaisesRegex(ValueError, case):
                        gate.validate("iroha_core", changed, summary(*sorted(changed)))
        self.assertEqual(required, gate.SETTLEMENT_TESTS)
        self.assertLessEqual(required, gate.REQUIRED_TESTS["iroha_core"])

    def test_oracle_gas_inventory_covers_the_core_module(self):
        source = gate.ROOT / "crates/iroha_core/src/smartcontracts/ivm/host/oracle_gas_tests.rs"
        cases = re.findall(r"^#\[test\]\s+fn (\w+)\(", source.read_text(encoding="utf-8"), re.M)
        module = "smartcontracts::ivm::host::tests::oracle_gas_tests::"
        self.assertEqual(gate.ORACLE_GAS_TESTS, {module + case for case in cases})

    def test_oracle_gas_requires_each_exact_core_case(self):
        module = "smartcontracts::ivm::host::tests::oracle_gas_tests::"
        required = {module + case for case in (
            "oracle_batch_preflights_the_aggregate_price_before_queueing",
            "oracle_bounded_quotes_match_core_preparation",
            "oracle_lock_open_charges_the_instruction_and_the_full_custody_tlv",
            "oracle_mixed_queue_matches_lean_at_both_funding_boundaries",
            "oracle_native_reservations_cover_metered_queues_and_refund_the_difference",
            "oracle_ordered_queue_matches_the_lean_threshold_and_net_charge",
            "oracle_reserve_minimum_agrees_with_production_preparation",
            "oracle_subscription_and_batch_match_lean_at_funding_boundaries",
            "oracle_sysvar_payload_uses_the_schedule_and_saturates",
        )}
        planned = required | gate.SETTLEMENT_TESTS | gate.ORACLE_PROFILE_TESTS | {module + "another_valid_test"}
        gate.validate("iroha_core", planned, summary(*sorted(planned)))
        for case in sorted(required):
            for replacement in (set(), {case + "_other"}, {"other::" + case}):
                with self.subTest(case=case, replacement=replacement):
                    changed = (planned - {case}) | replacement
                    with self.assertRaisesRegex(ValueError, case):
                        gate.validate("iroha_core", changed, summary(*sorted(changed)))

    def test_oracle_profile_admission_prices_and_gas_setup_are_required(self):
        reading = "smartcontracts::ivm::host::oracle_reading::tests::"
        host = "smartcontracts::ivm::host::tests::authenticated_test_probe_"
        expected = {
            "executor::oracle_profile_admission_tests::aggregation_tracks_the_current_root_and_never_runs_at_genesis",
            "runtime::catalog::oracle_profile::tests::oracle_host_is_reviewable_but_neither_advertised_nor_selectable",
            "smartcontracts::ivm::profile::tests::oracle_candidate_is_distinct_and_unavailable_for_execution",
            reading + "oracle_clocks_follow_the_execution_class_on_a_shared_host",
            reading + "oracle_registry_and_native_instruction_prices_agree",
            reading + "oracle_view_requires_a_header_and_generic_host_stays_closed",
            reading + "reading_follows_registration_history_and_active_version",
            reading + "reading_is_refused_without_state_or_with_a_future_event",
            host + "completes_unit_and_preserves_syscall_observation",
            host + "setup_gas_matches_real_root_and_staging_work",
        }
        for name in sorted(expected):
            with self.subTest(missing=name):
                self.assertTrue(any(s in name for s in gate.SCENARIOS["iroha_core"]))
                changed = gate.ORACLE_GAS_TESTS | gate.SETTLEMENT_TESTS | (expected - {name}) | {name + "_other"}
                with self.assertRaisesRegex(ValueError, name):
                    gate.validate("iroha_core", changed, summary(*sorted(changed)))

    def test_subscription_refusal_and_success_paths_are_required(self):
        required = (
            "subscription_json_distinguishes_document_limit_from_local_refusal",
            "subscription_json_failure_discards_only_the_staged_queue",
            "local_refusal_subscription_usage_arguments_defer",
            "local_refusal_subscription_metadata_readings_defer",
            "subscription_bill_fixed_plan_transfers_and_reschedules",
            "subscription_bill_short_reserve_rolls_back_all_five_priced_instructions",
            "subscription_usage_recording_and_billing_use_nominal_quantities",
            "subscription_plan_metadata_rejects_negative_usage_unit_price",
            "subscription_bill_failed_reschedules_and_records_invoice",
            "subscription_bill_suspends_after_max_failures",
        )
        for case in required:
            with self.subTest(case=case):
                self.assertIn(case, gate.SCENARIOS["iroha_core"])

    def test_inventory_lists_filtered_and_normally_ignored_cases(self):
        with TemporaryDirectory() as temp:
            selected_names = sorted(gate.REQUIRED_TESTS["ivm_group_04"] | {"kotodama_call_facts::new_probe"})

            def run(command, **kwargs):
                self.assertIn("--test-threads=1", command)
                self.assertEqual(kwargs["cwd"], gate.ROOT / "crates/ivm")
                kwargs["stdout"].write(execution(*selected_names).encode())

            root = Path(temp)
            selected = listing(*selected_names)
            inventory = listing(*selected_names, "ignored", *(f"other{i}" for i in range(4)))
            with (patch.object(gate.subprocess, "check_output",
                               side_effect=[selected, inventory, listing("ignored")]),
                  patch.object(gate.subprocess, "run", side_effect=run)):
                count, files = gate.suite("ivm_group_04", Path("binary"), {}, root)
                self.assertEqual(count, len(selected_names))
                self.assertEqual(files, {name: gate.digest(root / name) for name in (
                    "ivm_group_04.log", "ivm_group_04.inventory.json")})
                gate.check_files(root, files)
                for name in files:
                    path = root / name
                    data = path.read_bytes()
                    path.write_bytes(data + b"changed")
                    with self.subTest(file=name), self.assertRaisesRegex(ValueError, name):
                        gate.check_files(root, files)
                    path.write_bytes(data)
            self.assertEqual(json.loads((root / "ivm_group_04.inventory.json").read_text()), {
                "selected": selected_names,
                "filtered": ["ignored", "other0", "other1", "other2", "other3"],
                "normally_ignored": ["ignored"],
            })

    def test_inventory_rejects_inconsistent_discovery_and_result_counts(self):
        (chosen,) = gate.SCENARIOS["kotodama_toolchain"]
        unselected = ("other", "two", "three", "four", "five")
        full = listing(chosen, *unselected)
        transcript = execution(chosen)
        cases = {
            "ignored test reported as run": (listing(chosen), full, listing(chosen), transcript),
            "missing execution": (listing(chosen), full, listing(), summary(chosen)),
            "wrong running count": (listing(chosen), full, listing(), transcript.replace("running 1", "running 99")),
            "wrong test started": (listing(chosen), full, listing(), transcript.replace(chosen + " ...", chosen + "_wrong ...")),
            "failed row": (listing(chosen), full, listing(), transcript.replace("... ok", "... FAILED")),
            "duplicate pass": (listing(chosen), full, listing(), transcript.replace("... ok", "... ok\nok")),
            "matching case omitted": (listing(chosen), listing(chosen, chosen + "_other",
                                                                *unselected[1:]), listing(), execution(chosen)),
            "extra selected case": (listing(chosen, "other"), full, listing(), execution(chosen, "other")),
            "duplicate selected": (listing(chosen, chosen), full, listing(), execution(chosen)),
            "duplicate full": (listing(chosen), listing(chosen, *unselected, "other"), listing(), execution(chosen)),
            "duplicate ignored": (listing(chosen), full, listing("other", "other"), execution(chosen)),
            "truncated listing": (listing(chosen), full.split("\n\n")[0], listing(), execution(chosen)),
            "unparsed row": (listing(chosen), full.replace("other: test", "other: ???"), listing(), execution(chosen)),
            "wrong total": (listing(chosen), full.replace("6 tests", "5 tests"), listing(), execution(chosen)),
            "wrong filtered": (listing(chosen), full, listing(), execution(chosen).replace("5 filtered", "4 filtered")),
        }
        for label, (selected, inventory, ignored, log) in cases.items():
            with self.subTest(label=label), TemporaryDirectory() as temp:
                def run(command, **kwargs):
                    kwargs["stdout"].write(log.encode())

                with (patch.object(gate.subprocess, "check_output", side_effect=[selected, inventory, ignored]),
                      patch.object(gate.subprocess, "run", side_effect=run), self.assertRaises(ValueError)):
                    gate.suite("kotodama_toolchain", Path("binary"), {}, Path(temp))

    def test_output_measurement_inventory_covers_rollback_and_unwind(self):
        prefix = "smartcontracts::ivm::host::output_measurement_tests::"
        for case in (
            "actual_counting_sink_overflow_remains_a_deterministic_limit_violation",
            "allocator_and_malformed_encoders_cannot_claim_a_byte_overflow",
            "deterministic_output_fault_keeps_diagnostic_drains_but_never_certified_artifacts",
            "encoder_unwind_cannot_export_prior_effects_or_a_partial_measurement",
            "interrupted_staged_syscall_keeps_the_prior_effect_and_prevents_export",
            "measurement_failures_survive_nested_rollback_and_limit_reconfiguration",
            "prior_output_limit_refusal_stops_the_encoder_before_local_work",
            "real_map_scratch_refusal_keeps_original_owner_and_prevents_artifact_export",
            "refused_staged_suffix_retains_the_budget_fault_and_no_partial_effects",
            "staged_effects_restore_the_prefix_and_accounting_before_a_successful_retry",
            "unfinished_child_blocks_root_exports_and_rollback_restores_the_definition_boundary",
        ):
            with self.subTest(case=case):
                self.assertIn(prefix + case, gate.REQUIRED_TESTS["iroha_core"])
        self.assertIn(prefix, gate.SCENARIOS["iroha_core"])

    def test_native_host_roster_selects_the_expected_targets_and_queries(self):
        sizes = {
            "iroha_core": 40, "iroha_core_group_03": 8, "ivm": 28,
            "ivm_group_02": 5, "ivm_group_03": 2, "ivm_group_04": 6,
            "ivm_group_07": 1, "ivm_group_08": 10, "ivm_group_09": 1,
        }
        self.assertEqual({key: len(set(names)) for key, names in gate.HOST_BEHAVIOR_TESTS.items()}, sizes)
        args = gate.TEST_ARGS.split()
        targets = [name for option, name in zip(args, args[1:]) if option == "--test"]
        for suite, names in gate.HOST_BEHAVIOR_TESTS.items():
            with self.subTest(suite=suite):
                self.assertEqual(len(names), len(set(names)))
                self.assertLessEqual(set(names), gate.REQUIRED_TESTS[suite])
                if "_group_" in suite:
                    self.assertEqual(targets.count(suite), 1)
        for case in (
            "execute_query_syscall_returns_norito_response_and_gas",
            "execute_query_rejects_oversized_singular_response_before_output_allocation",
            "dispatched_failed_query_consumes_its_fail_closed_reserve",
            "production_dispatch_tests::ledger_entrypoint_tracks_each_context_and_clears_after_rebind",
            "production_dispatch_tests::ledger_json_build_checks_schema_words_and_publishes_exact_fields",
            "production_dispatch_tests::ledger_json_getters_distinguish_absence_from_wrong_type",
            "production_dispatch_tests::ledger_uid_quote_counts_only_member_balances_and_requires_live_grant",
        ):
            self.assertIn("smartcontracts::ivm::host::tests::" + case, gate.HOST_BEHAVIOR_TESTS["iroha_core"])

    def test_merkle_path_cases_are_mandatory_and_keep_broad_discovery(self):
        suite = "ivm_group_08"
        path = "syscalls::test_get_merkle_path_syscall"
        self.assertLessEqual({path, path + "_out_of_bounds"}, gate.REQUIRED_TESTS[suite])
        # A new case matching the same filter must be discovered, run and counted.
        selected = sorted(gate.REQUIRED_TESTS[suite] | {path + "_another_boundary"})
        filtered = [f"other::case_{i}" for i in range(5)]

        def run(command, **options):
            self.assertNotIn("--exact", command)
            options["stdout"].write(execution(*selected).encode())

        with (TemporaryDirectory() as temp,
              patch.object(gate.subprocess, "check_output", side_effect=[
                  listing(*selected), listing(*selected, *filtered), listing(),
              ]) as discover, patch.object(gate.subprocess, "run", side_effect=run)):
            total, _ = gate.suite(suite, Path("binary"), {}, Path(temp))
            self.assertNotIn("--exact", discover.call_args_list[0].args[0])
            self.assertEqual(total, len(selected))
            inventory = json.loads((Path(temp) / f"{suite}.inventory.json").read_text())
            self.assertEqual(inventory["selected"], selected)
            self.assertEqual(inventory["filtered"], filtered)

    def test_native_host_inventory_rejects_ignored_or_filtered_required_case(self):
        suite = "ivm_group_07"
        required = "privacy_enforcement::valcom_declassifies_matching_private_operands"
        selected = listing(required)
        for label, inventory, ignored in (
            ("ignored", selected, selected),
            ("missing from full inventory", listing(required + "_other"), listing()),
        ):
            with (self.subTest(reason=label), TemporaryDirectory() as temp,
                  patch.object(gate.subprocess, "check_output", side_effect=[selected, inventory, ignored]),
                  patch.object(gate.subprocess, "run") as runner, self.assertRaises(ValueError)):
                gate.suite(suite, Path("binary"), {}, Path(temp))
            runner.assert_not_called()

    def test_individual_filters_always_have_an_exact_required_test(self):
        # Only module and prefix filters intentionally select an open set.
        for target, selectors in gate.SCENARIOS.items():
            for selector in selectors:
                if selector.endswith(("::", "_")):
                    continue
                with self.subTest(target=target, selector=selector):
                    self.assertTrue(any(
                        name == selector or name.endswith("::" + selector)
                        for name in gate.REQUIRED_TESTS[target]
                    ), selector)

    def test_qualification_requires_named_cases_before_execution(self):
        for name, case in (
            *((target, name) for target, names in gate.HOST_BEHAVIOR_TESTS.items() for name in names),
            *(("iroha_core", name) for name in gate.SETTLEMENT_TESTS),
            ("ivm_group_01", "abi_hash_table::abi_hash_markdown_matches_computed_values"),
            ("iroha_core", "smartcontracts::ivm::host::instruction_bridge::tests::only_the_lifecycle_host_grants_obligation_operations"),
            ("ivm_abi", "syscalls::axt_pair::tests::pair_header_alone_cannot_claim_contract_identity"),
            ("ivm_abi", "syscalls::axt_pair::tests::pair_has_one_new_contract_only_operation"),
            ("ivm", "ivm::call_runtime::tests::axt_pair_reuses_only_the_fresh_single_blob_at_root_entry"),
            ("ivm", "ivm::tests::axt_pair_has_one_public_input_and_no_private_host_fallback"),
            ("ivm", "proof_coverage::tests::anchored_pair_is_inventoried_only_for_its_governed_profile"),
            ("ivm", "gas::tests::schedule_hash_binds_the_pair_root_charge_and_byte_linear_call"),
            ("ivm_group_01", "abi_syscall_list_golden::axt_pair_adds_only_the_governed_contract_syscall"),
            ("ivm_group_01", "abi_hash_versions::axt_pair_has_a_distinct_governed_abi"),
            ("kotodama_lang", "compiler::tests::governed_axt_pair_stages_owned_argument_once_only_on_the_selected_profile"),
            ("kotodama_lang", "compiler::tests::target_profile_follows_the_host_policy"),
            ("cli_smoke", "koto_build_named_axt_pair_profile_smoke"),
            ("koto", "gas::tests::codec_and_fixed_quotes_cover_complete_input_and_response_work"),
            ("iroha_core", "runtime::attestation::tests::the_release_advertises_dormant_profiles_while_each_root_requires_its_selection"),
            ("iroha_core", "runtime::catalog::axt_pair::tests::axt_pair_requires_governed_receipts_and_its_own_active_profile"),
            ("iroha_core", "smartcontracts::ivm::profile::tests::interfaces_resolve_one_abi_v1_profile"),
            ("iroha_core", "state::axt_source_transfer::ordinary::tests::axt_governed_signed_pair_redeems_atomically_once_after_restart"),
            ("ivm", "host::tests::oracle_schedule_abort_quote_enforces_the_prepared_descriptor_cap"),
            ("ivm", "host::tests::execution_summary_and_merkle_quotes_match_actual_costs"),
            ("ivm", "value_record::materialize_tests::funded_arguments_install_once_without_public_input_transport_or_record_decode"),
            ("ivm", "value_record::materialize_tests::funded_return_transfer_uses_explicit_escrow_and_preserves_call_descriptors"),
            ("ivm", "value_record::materialize_tests::empty_captured_root_is_metered_and_selection_invalidates_preparation"),
            ("ivm", "value_record::materialize_tests::funded_return_copy_retries_original_record_after_pool_shrink_and_guest_capacity_failure"),
            ("ivm", "gas::tests::oracle_schedule_binds_all_native_rates_and_quote_fields"),
            ("ivm", "gas::tests::schedule_hash_binds_domain_version_opcode_order_and_costs"),
            ("ivm", "gas::tests::schedule_hash_binds_every_named_host_formula_parameter_and_order"),
            ("ivm", "gas::tests::schedule_hash_binds_the_complete_live_ledger_query_formula"),
            ("ivm", "gas::tests::schedule_hash_binds_the_complete_live_vrf_formula"),
            ("ivm", "gas::tests::schedule_hash_binds_vrf_syscalls_to_the_vrf_formula_family"),
            ("ivm", "gas::tests::schedule_hash_binds_every_ledger_query_syscall_to_its_formula_family"),
            ("ivm", "gas::tests::schedule_hash_binds_every_staged_metering_phase_name_tag_and_order"),
            ("ivm", "gas::tests::schedule_hash_binds_exhaustive_syscall_metering_records"),
            ("koto", "gas::counted::tests::transfer_and_break_preserve_the_saved_index_and_common_exit"),
            ("koto", "gas::execution_tests::gas_bound_covers_numeric_calls_sums_and_counted_loops"),
            ("koto", "gas::page::tests::integer_reduction_uses_fresh_bytes_instead_of_the_guest_count"),
            ("koto", "gas::execution_tests::fixed_context_replies_bound_the_preflight_and_the_return"),
            ("koto", "gas::execution_tests::prepared_inputs_name_each_subscription_charge"),
            ("koto", "gas::tests::returned_core_quotes_keep_peak_unknown_and_charge_each_scall"),
            ("koto", "gas::execution_tests::subscription_documents_and_optional_effects_are_bounded_only_on_return"),
            ("koto", "verify::tests::lean_report_checks_directory_and_filename_aliases_on_the_output_volume"),
            ("koto", "verify::tests::lean_report_cannot_replace_an_export"),
            ("ivm_group_03", "gas_schedule_hash::schedule_hash_matches_expected_digest"),
            ("ivm_group_03", "host_syscall_coverage::abi_v1_allowed_syscalls_are_covered_by_lightweight_hosts"),
            ("ivm_group_03", "host_syscall_coverage::abi_v1_allowed_syscalls_have_one_exhaustive_host_metering_registry"),
            ("ivm_group_03", "host_syscall_coverage::abi_v1_prepare_paths_never_treat_an_allowed_syscall_as_unclassified"),
            ("ivm_group_03", "host_syscall_coverage::fastpq_batch_scope_syscalls_charge_fixed_gas_in_all_hosts"),
            ("ivm_group_03", "host_syscall_coverage::ledger_query_syscalls_use_the_descriptor_bound_v1_formula"),
            ("ivm_group_03", "host_syscall_coverage::normalize_norito_bytes_is_identical_across_lightweight_hosts"),
            ("ivm_group_03", "host_syscall_coverage::state_get_metering_reserves_available_gas_and_retains_its_exact_formula"),
            ("ivm_group_06", "numeric_syscalls::every_shipping_numeric_syscall_executes_with_a_semantic_assertion"),
            ("iroha_core", "smartcontracts::ivm::host::pointer_abi_tests::authorized_view_binding_rejects_effect_syscalls_before_input_decode"),
            ("iroha_core", "smartcontracts::ivm::host::pointer_abi_tests::axt_stage_anchored_spend_preserves_exact_signed_wire_in_call_order"),
            ("iroha_core", "smartcontracts::ivm::host::pointer_abi_tests::axt_touch_rejects_manifest_prefix_violation_with_context"),
            ("iroha_core", "smartcontracts::ivm::host::setup_snapshot_tests::create_nfts_recipient_prefix_reproduces_the_complete_account_snapshot"),
            ("iroha_core", "smartcontracts::ivm::host::tests::from_state_hydrates_zk_snapshots"),
            ("iroha_core", "smartcontracts::ivm::host::tests::local_refusal_subscription_metadata_readings_defer"),
            ("iroha_core", "smartcontracts::ivm::host::tests::local_refusal_subscription_usage_arguments_defer"),
            ("iroha_core", "smartcontracts::ivm::host::tests::nested_call_funding_refuses_without_effects_then_retries"),
            ("iroha_core", "smartcontracts::ivm::host::tests::nested_view_rollback_preserves_reads_but_discards_writes"),
            ("iroha_core", "smartcontracts::ivm::host::tests::subscription_json_distinguishes_document_limit_from_local_refusal"),
            ("iroha_core", "smartcontracts::ivm::host::tests::subscription_json_failure_discards_only_the_staged_queue"),
            ("iroha_core", "smartcontracts::ivm::host::tests::subscription_plan_metadata_rejects_negative_usage_unit_price"),
            ("iroha_core", "smartcontracts::ivm::host::tests::fixed_context_preflight_matches_canonical_publication"),
            ("iroha_core", "smartcontracts::ivm::host::tests::native_event_preparation_does_not_traverse_guest_values_before_gas_reservation"),
            ("iroha_core", "smartcontracts::ivm::host::tests::oracle_balance_query_matches_the_measured_budget_and_refund"),
            ("iroha_core", "smartcontracts::ivm::host::tests::subscription_bill_failed_reschedules_and_records_invoice"),
            ("iroha_core", "smartcontracts::ivm::host::tests::subscription_bill_fixed_plan_transfers_and_reschedules"),
            ("iroha_core", "smartcontracts::ivm::host::tests::subscription_bill_short_reserve_rolls_back_all_five_priced_instructions"),
            ("iroha_core", "smartcontracts::ivm::host::tests::subscription_bill_suspends_after_max_failures"),
            ("iroha_core", "smartcontracts::ivm::host::tests::subscription_usage_recording_and_billing_use_nominal_quantities"),
            ("ivm_group_01", "abi_syscall_list_golden::abi_syscall_list_matches_golden"),
            ("ivm_group_04", "kotodama_call_facts::a_private_list_argument_aliases_only_the_handle_selected_at_runtime"),
            ("ivm_group_06", "pointer_type_ids_golden::pointer_type_ids_match_golden"),
            ("kotodama_lang", "compiler::call_facts::tests::a_fact_that_a_later_caller_refutes_leaves_nothing_behind"),
            ("kotodama_lang", "pointer_literals::tests::pointer_constructors_reject_external_runtime_parameters_during_check"),
            ("kotodama_lang", "pointer_literals::tests::axt_runtime_spend_bytes_decode_the_exact_pointer_type_before_staging"),
            ("kotodama_lang", "pointer_literals::tests::axt_runtime_spend_bytes_do_not_admit_other_types_or_constructors"),
            ("kotodama_lang", "pointer_literals::tests::pointer_constructors_preserve_literals_specialization_and_typed_parameters"),
            ("kotodama_lang", "pointer_literals::tests::encoded_pointer_bytes_preserve_the_carrier_contract"),
            ("kotodama_lang", "pointer_literals::tests::axt_pointer_literals_check_and_build_reject_invalid_payloads_identically"),
            ("kotodama_lang", "pointer_literals::tests::axt_pointer_literals_preserve_valid_bindings_and_specialized_calls"),
            ("iroha_core", "state::axt_source_transfer::ordinary::tests::axt_governed_contract_rejects_unverified_claim"),
            ("iroha_core", "state::axt_source_transfer::ordinary::tests::axt_governed_signed_contract_redeems_once_after_restart"),
            ("kotodama_lang", "verify::tests::ledger::only_fresh_ledgers_have_nonnegative_partition_balances"),
            ("kotodama_lang", "verify::tests::typed_verification_cannot_claim_a_requested_bytecode_check_without_an_image"),
            ("kotodama_lang", "verify::tests::strict_coverage_requires_a_contract_for_every_public_entry"),
            ("kotodama_lang", "verify::tests::progress::progress_is_erased_and_certified_alongside_actual_bytecode"),
            ("kotodama_toolchain", "koto_test_driver::tests::a_literal_argument_in_one_file_does_not_replace_a_value_passed_in_another"),
            ("koto", "gas::tests::private_calls_price_each_return_and_refuse_recursion_or_overflow"),
            ("koto", "verify::tests::lean_requires_a_term_for_every_proved_goal"),
            ("koto", "verify::tests::gas_bound_gates_verification_and_publication_on_the_same_image"),
            ("core_api", "contracts::ivm_proved::four_validator_ivm_proved_rejects_unavailable_execution_and_preserves_state"),
        ):
            with self.subTest(case=case), TemporaryDirectory() as temp:
                self.assertTrue(any(selector in case for selector in gate.SCENARIOS[name]))
                other = case + "_unrelated"
                cases = (set(gate.REQUIRED_TESTS[name]) - {case}) | {other}
                cases.update(s + "case" for s in gate.SCENARIOS[name] if not any(s in t for t in cases))
                selected = listing(*sorted(cases))
                with (patch.object(gate.subprocess, "check_output", side_effect=[selected, selected, listing()]),
                      patch.object(gate.subprocess, "run") as runner, self.assertRaisesRegex(ValueError, case)):
                    gate.suite(name, Path("binary"), {}, Path(temp))
                runner.assert_not_called()

    @unittest.skipUnless(os.name == "posix", "requires the POSIX observer relay")
    def test_a_neighbor_cannot_replace_the_delayed_driver_during_discovery(self):
        selected = listing(*sorted((gate.REQUIRED_TESTS["core_api"] - {gate.DELAYED})
                                   | {gate.DELAYED + "_unrelated"}))
        with (TemporaryDirectory() as temp,
              patch.object(gate.subprocess, "check_output", return_value=selected) as discover,
              patch.object(gate.subprocess, "run") as runner,
              self.assertRaisesRegex(ValueError, gate.DELAYED)):
            gate.suite("core_api", Path("binary"), {}, Path(temp))
        discover.assert_called_once()
        runner.assert_not_called()

    def test_required_ignored_network_case_is_accounted_for(self):
        selected = listing(*sorted(gate.REQUIRED_TESTS["core_api"]))
        with (TemporaryDirectory() as temp,
              patch.object(gate.subprocess, "check_output", side_effect=[selected, selected, listing()]),
              patch.object(gate.subprocess, "run") as runner, self.assertRaisesRegex(ValueError, "IvmProved")):
            gate.suite("core_api", Path("binary"), {}, Path(temp))
        runner.assert_not_called()

    def test_final_report_retains_only_the_hashes_checked_before_later_processes(self):
        for change in (None, "core_api.log", "core_api.inventory.json", "proof.log", "published.to",
                       "published.manifest.json", "refused.to", "refused.manifest.json"):
            with self.subTest(changed=change), TemporaryDirectory() as temp:
                root = Path(temp)
                evidence = root / "evidence"
                binary = root / "binary"
                binary.write_bytes(b"fixture")
                args = ["qualify", str(evidence), "--bin-target", str(root / "bins"),
                        "--test-target", str(root / "tests")]

                def emit(name):
                    (evidence / name).write_bytes(name.encode())
                    return gate.digest(evidence / name)

                def binaries(cargo, arguments, target, required):
                    return dict.fromkeys(required, binary)

                def prove(*args):
                    return IMAGE, emit("driver.proof.json"), emit("proof.log")

                def publish(*args):
                    return 25, {name: emit(name) for name in (
                        "published.to", "published.manifest.json", "published.log", "refused.log")}

                def run(name, *args):
                    if name == "sumeragi" and change:
                        (evidence / change).write_bytes(b"later output")
                    return 1, {name + suffix: emit(name + suffix) for suffix in (".log", ".inventory.json")}

                with (patch("sys.argv", args), patch.object(gate, "sources", return_value="tree"),
                      patch.object(gate, "programs", side_effect=binaries),
                      patch.object(gate, "SCENARIOS", {"core_api": (), "sumeragi": ()}),
                      patch.object(gate, "suite", side_effect=run),
                      patch.object(gate, "prove", side_effect=prove),
                      patch.object(gate, "publication", side_effect=publish)):
                    self.assertEqual(gate.main(), int(change is not None))
                report = json.loads((evidence / "qualification.json").read_text())
                self.assertEqual(report["stage"], "finished")
                self.assertEqual(report["passed"], change is None)
                self.assertEqual(report["checks"], {"core_api": 1, "sumeragi": 1})
                self.assertEqual(len(report["failures"]), int(change is not None))
                for field, name in (("transcripts", "core_api.log"),
                                    ("inventories", "core_api.inventory.json"),
                                    ("transcripts", "proof.log")):
                    self.assertEqual(report[field][name], hashlib.sha256(name.encode()).hexdigest())
                self.assertEqual(report["published_sha256"], hashlib.sha256(b"published.to").hexdigest())
                self.assertEqual(report["manifest_sha256"], hashlib.sha256(b"published.manifest.json").hexdigest())

    def test_a_failed_build_keeps_candidate_identity_and_failure(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            evidence = root / "evidence"
            args = ["qualify", str(evidence), "--bin-target", str(root / "bins"),
                    "--test-target", str(root / "tests")]
            with (patch("sys.argv", args), patch.object(gate, "sources", return_value="tree"),
                  patch.object(gate, "programs", side_effect=ValueError("missing executable")),
                  self.assertRaisesRegex(ValueError, "missing executable")):
                gate.main()
            record = json.loads((evidence / "qualification.json").read_text())
            self.assertFalse(record["passed"])
            self.assertEqual(record["failures"], ["test build"])
            self.assertEqual(record["sources"], "tree")
            self.assertEqual(record["cargo_lock_sha256"], gate.digest(gate.ROOT / "Cargo.lock"))
            self.assertRegex(record["revision"], r"^[a-f0-9]{40}$")

    def test_missing_compiler_or_host_regressions_are_rejected(self):
        for name, missing in (
            ("iroha_core", "oracle_balance_query_matches_the_measured_budget_and_refund"),
            ("iroha_core", "get_account_balance_syscall_"),
            ("kotodama_lang", "compiler::call_facts::tests::"),
            ("koto", "verify::tests::lean_requires_a_term_for_every_proved_goal"),
            ("koto", "verify::tests::lean_exports_only_certified_goals_of_partial_reports"),
            ("koto", "verify::tests::lean_source_and_bytecode_with_the_same_stem_both_survive"),
            ("koto", "verify::tests::lean_names_are_unique_after_sanitization_and_case_folding"),
            ("kotodama_toolchain", "koto_test_driver::tests::a_literal_argument_in_one_file"),
        ):
            with self.subTest(name=name):
                self.assertTrue(any(s.startswith(missing) for s in gate.SCENARIOS[name]))
                partial = listing(*(f"{s}case" for s in gate.SCENARIOS[name] if not s.startswith(missing)))
                with patch.object(gate.subprocess, "check_output", return_value=partial):
                    with self.assertRaisesRegex(ValueError, "no test found"):
                        gate.suite(name, Path("binary"), {}, Path("."))

    def test_proof_must_identify_the_actual_compiler_and_driver_source(self):
        with TemporaryDirectory() as temp, patch.object(gate.subprocess, "run") as run:
            root = Path(temp)
            compiler = root / "koto"
            compiler.write_bytes(b"koto")
            source = root / "integration_tests/tests/threshold_escrow/drain.ko"
            source.parent.mkdir(parents=True)
            source.write_bytes(b"Drain")
            report = proof()
            # Fixed Iroha hashes. The compiler vector also requires the low-bit marker.
            report["subject"].update(
                source="drain.ko",
                source_hash="2f17ea49209008884f7fc33389de312aaa28907f16fccc064440190632cd99f5",
                graph_hash="7bbb9453c0fd5daa92a85711effa9b59eacfbf3a1542e2403834b33a3af19311",
                compiler="503235fbe578ffe811de38931c23472ff4bf86cf11731db61439ab8797a9b8f3",
            )
            with patch.object(gate, "ROOT", root):
                for field in [None, "compiler", "source", "source_hash", "graph_hash", "replaced", "stale"]:
                    with self.subTest(field=field):
                        output = root / str(field)
                        output.mkdir()
                        candidate = {**report, "subject": report["subject"].copy()}
                        if field and field not in ("replaced", "stale"):
                            candidate["subject"][field] = "other.ko" if field == "source" else "ab" * 32
                        raw = json.dumps(candidate).encode()
                        evidence = output / "driver.proof.json"
                        if field == "stale":
                            evidence.write_bytes(raw)

                        def emit(command, **options):
                            if command[0] == compiler:
                                self.assertEqual(command[1:4], ["verify", "--format", "json"])
                                self.assertEqual(options["stdout"], subprocess.PIPE)
                                evidence.write_bytes(raw + (b" " if field == "replaced" else b""))
                            return subprocess.CompletedProcess(command, 0, raw)

                        run.side_effect = emit
                        if field in ("replaced", "stale"):
                            with self.assertRaisesRegex(ValueError, "proof report"):
                                gate.prove(compiler, output, {})
                        elif field:
                            with self.assertRaisesRegex(ValueError, "proof inputs"):
                                gate.prove(compiler, output, {})
                        else:
                            self.assertEqual(gate.prove(compiler, output, {}),
                                             (IMAGE, gate.digest(output / "driver.proof.json"),
                                              gate.digest(output / "proof.log")))

    def test_verifier_must_succeed_and_create_a_regular_proof_report(self):
        with TemporaryDirectory() as temp, patch.object(gate.subprocess, "run") as run:
            root = Path(temp)
            for case in ("missing", "symlink", "nonzero"):
                with self.subTest(case=case):
                    output = root / case
                    output.mkdir()
                    compiler = root / "koto"
                    raw = json.dumps(proof()).encode()

                    def emit(command, **options):
                        if command[0] == compiler:
                            options["stderr"].write(b"verifier diagnostic\n")
                            if case == "symlink":
                                target = root / "elsewhere"
                                target.write_bytes(raw)
                                (output / "driver.proof.json").symlink_to(target)
                        return subprocess.CompletedProcess(command, 1 if case == "nonzero" else 0, raw)

                    run.side_effect = emit
                    error = subprocess.CalledProcessError if case == "nonzero" else ValueError
                    with self.assertRaises(error):
                        gate.prove(compiler, output, {})
                    self.assertEqual((output / "proof.log").read_bytes(), b"verifier diagnostic\n" + raw)

    def test_acceptance_binaries_require_the_bundle_deploy_profile(self):
        with TemporaryDirectory() as temp:
            target = Path(temp).resolve()
            binary = target / "deploy" / "koto"
            binary.parent.mkdir()
            binary.write_bytes(b"koto")
            profile = {"opt_level": "3", "debug_assertions": False, "test": False}
            message = {"reason": "compiler-artifact", "executable": str(binary),
                       "filenames": [str(binary)], "profile": profile,
                       "target": {"name": "koto", "kind": ["bin"],
                                  "src_path": str(gate.ROOT / "crates/kotodama_toolchain/src/bin/koto.rs")}}
            with patch.object(gate.subprocess, "check_output") as cargo:
                cargo.return_value = json.dumps(message).encode()
                self.assertEqual(gate.programs(["cargo"], gate.BIN_ARGS, target, {"koto"}),
                                 {"koto": binary})
                command = cargo.call_args.args[0]
                self.assertEqual(command[command.index("--profile") + 1], "deploy")
                for key, value in [("opt_level", "0"), ("opt_level", "1"),
                                   ("debug_assertions", True), ("test", True)]:
                    with self.subTest(key=key, value=value), self.assertRaises(ValueError):
                        cargo.return_value = json.dumps({
                            **message, "profile": {**profile, key: value},
                        }).encode()
                        gate.programs(["cargo"], gate.BIN_ARGS, target, {"koto"})
                other = target / "release" / "koto"
                other.parent.mkdir()
                other.write_bytes(binary.read_bytes())
                for change in [{"target": {"name": "koto", "kind": ["example"]}},
                               {"executable": str(other), "filenames": [str(other)]}]:
                    with self.subTest(change=change), self.assertRaises(ValueError):
                        cargo.return_value = json.dumps({**message, **change}).encode()
                        gate.programs(["cargo"], gate.BIN_ARGS, target, {"koto"})

    def test_scoped_proof_needs_all_checkers_and_both_entries(self):
        self.assertEqual(gate.driver_proof(proof()), IMAGE)
        for change in [
            lambda doc: doc.update(proved=False),
            lambda doc: doc["units"].clear(),
            lambda doc: doc["units"][0]["obligations"].pop(),
            lambda doc: doc["units"][0]["obligations"][0].update(certificate=None),
            lambda doc: doc["units"][0]["obligations"][1].update(status="unknown"),
            lambda doc: doc["subject"].update(require_coverage=False),
            lambda doc: doc["checkers"][0].update(status="not_run"),
            lambda doc: doc["checkers"][2]["functions"].update(validated=1),
            lambda doc: doc["checkers"][-1].update(scope="prepared_root_execution"),
            lambda doc: doc["checkers"][-1].update(schedule_hash=""),
            lambda doc: doc["checkers"][-1].update(schedule_hash="ab" * 32),
            lambda doc: doc["checkers"][-1].update(pricing_hash="ab" * 32),
            lambda doc: doc["checkers"][-1].pop("pricing_hash"),
            lambda doc: doc["checkers"][-1].update(native_transfer_gas=181),
            lambda doc: doc["checkers"][-1].update(max_argument_record_gas=3_465_033),
            lambda doc: doc["checkers"][-1].update(value_utility_base=31),
            lambda doc: doc["checkers"][-1].update(value_utility_base=32.0),
            lambda doc: doc["checkers"][-1]["entries"][0].update(argument_record_upper_bound=False),
            lambda doc: doc["checkers"][-1].update(max_return_record_bytes=1_048_538),
            lambda doc: doc["checkers"][-1]["entries"][0].update(argument_record_upper_bound=1),
            lambda doc: doc["checkers"][-1]["entries"][0].pop("argument_record_upper_bound"),
            lambda doc: doc["checkers"][-1].update(state_value_codec_base=33),
            lambda doc: doc["checkers"][-1]["entries"].pop(),
            lambda doc: doc["checkers"][-1]["entries"][0].update(upper_bound=gate.GAS_LIMIT + 1),
        ]:
            candidate = proof()
            change(candidate)
            with self.subTest(change=change), self.assertRaises(ValueError):
                gate.driver_proof(candidate)

    def test_drain_cannot_hide_a_missing_obligation_by_adjusting_totals(self):
        self.assertEqual(gate.driver_proof(proof()), IMAGE)
        for index, entry, field in [(1, 0, "source_obligations"), (2, 1, "source_obligations"),
                                    (3, 0, "bytecode_obligations"), (4, 1, "bytecode_obligations")]:
            doc = proof()
            doc["units"][index]["obligations"].pop()
            doc["entries"][entry][field] -= 1
            doc["totals"]["proved"] -= 1
            with self.subTest(index=index), self.assertRaises(ValueError):
                gate.driver_proof(doc)

    def test_drain_requires_the_reviewed_obligations_and_certificate_summaries(self):
        for index in range(5):
            for key, value in [
                ("id", "another-contract/goal/0"), ("kind", "unsupported"), ("title", "trivial"),
                ("counterexample", {"pending": "-1"}), ("detail", "incomplete"),
                ("certificate", {"nodes": -1, "digest": "ab" * 32}),
                ("certificate", True), ("certificate", {"nodes": 3}),
                ("certificate", {"nodes": 0, "digest": "ab" * 32}),
                ("certificate", {"nodes": True, "digest": "ab" * 32}),
                ("certificate", {"nodes": 3, "digest": "AB" * 32}),
                ("certificate", {"nodes": 3, "digest": "aa" * 32}),
                ("certificate", {"nodes": 3, "digest": "ab"}),
            ]:
                doc = proof()
                doc["units"][index]["obligations"][0][key] = value
                with self.subTest(unit=index, key=key, value=value), self.assertRaises(ValueError):
                    gate.driver_proof(doc)
        for field in ("detail", "counterexample", "kind", "id", "certificate", "status", "title"):
            doc = proof()
            del doc["units"][1]["obligations"][0][field]
            with self.subTest(missing=field), self.assertRaises(ValueError):
                gate.driver_proof(doc)
        for i in (3, 4):
            doc = proof()
            goals = doc["units"][i]["obligations"]
            goals[-1]["title"] = goals[-2]["title"]
            with self.subTest(unit=i, missing="ledger effects"), self.assertRaises(ValueError):
                gate.driver_proof(doc)

    def test_drain_checker_identities_and_entry_counts_are_exact(self):
        expected = (gate.ROOT / "formal/lean/lean-toolchain").read_text().strip()
        self.assertEqual(expected, "leanprover/lean4:v" + proof()["checkers"][0]["version"])
        for change in [
            lambda doc: doc["subject"].update(kind="function"),
            lambda doc: doc["assumptions"].clear(),
            lambda doc: doc["assumptions"].append("unverified precondition"),
            lambda doc: doc["assumptions"].__setitem__(0, "unconditional termination"),
            lambda doc: doc["checkers"][-1]["entries"][0].update(detail="unsupported"),
            lambda doc: doc["checkers"][0].update(version="unreviewed"),
            lambda doc: doc["checkers"][1].update(version="2"),
            lambda doc: doc["checkers"][2].update(version="2"),
            lambda doc: doc["units"][2]["obligations"].reverse(),
            lambda doc: doc["units"][4]["obligations"].reverse(),
            lambda doc: doc["checkers"][2]["functions"].update(total=2.0),
            lambda doc: doc["entries"][0].update(invariants=0),
            lambda doc: doc["entries"][1].update(requires=0),
            lambda doc: doc["entries"][1].update(ensures=True),
            lambda doc: doc["totals"].update(refuted=False),
            lambda doc: doc["totals"].update(proved=20.0),
        ]:
            doc = proof()
            change(doc)
            with self.subTest(change=change), self.assertRaises(ValueError):
                gate.driver_proof(doc)

    def test_proof_is_bound_to_the_executable_image_and_default_policy(self):
        for field, value in [
            ("compiler_policy", "ab" * 32), ("artifact_hex", (ARTIFACT + b"x").hex()),
            ("image_hash", "ab" * 32), ("artifact_hex", ARTIFACT.hex().upper()),
            ("invariant_scope", "upgrade"), ("queued_ledger", True),
            ("imports", [{"path": "other.to"}]), ("callees", ["other"]),
        ]:
            candidate = proof()
            candidate["subject"][field] = value
            with self.subTest(field=field), self.assertRaises(ValueError):
                gate.driver_proof(candidate)
        # Recompute the image digest as well, so the header check must catch the change.
        for offset in (0, 4, 5, 6, 7, 15, 16, 47):
            image = bytearray(ARTIFACT)
            image[offset] ^= 1
            digest = bytearray(hashlib.blake2b(image, digest_size=32).digest())
            digest[-1] |= 1
            candidate = proof()
            candidate["subject"].update(artifact_hex=image.hex(), image_hash=digest.hex())
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                gate.driver_proof(candidate)

    def test_progress_alone_cannot_replace_complete_driver_coverage(self):
        for change in [
            lambda doc: doc.update(specified=False),
            lambda doc: doc["subject"].update(host_profile="other"),
            lambda doc: doc["totals"].update(unknown=1),
            lambda doc: doc["units"].pop(),
            lambda doc: doc["entries"].pop(),
            lambda doc: doc["entries"][0].update(success="unreachable"),
            lambda doc: doc["entries"][0].update(implicit_faults=False),
            lambda doc: doc["entries"][1].update(bytecode_obligations=2),
            lambda doc: doc["units"][1]["obligations"][0].update(status="refuted"),
            lambda doc: doc["units"][-1]["obligations"][0].update(certificate=None),
            lambda doc: doc["units"][-1]["obligations"][0].update(id="Drain::tick/ensures/0"),
            lambda doc: doc["units"][-1]["obligations"][0].update(id="Drain::tick/ensures/1"),
            lambda doc: doc["checkers"][-1]["entries"][0].update(upper_bound=True),
        ]:
            candidate = proof()
            change(candidate)
            with self.subTest(change=change), self.assertRaises(ValueError):
                gate.driver_proof(candidate)

    def test_admits_only_distinct_ordered_certified_transactions_and_exact_replay(self):
        log = transcript()
        gate.validate("core_api", {COUNTER, gate.PAID, gate.DELAYED}, log, IMAGE)
        for before, after in [
            (IMAGE, "d0" * 32), ("gas_limit=10000000", "gas_limit=999"),
            (ABI, "ab" * 32), (SCHEDULE, "ab" * 32), (POLICY, "ab" * 32),
            (PRICING, "ab" * 32),
            ("transfer=180", "transfer=181"), ("codec=32", "codec=33"),
            ("KOTODAMA_PROFILE", "MISSING_PROFILE"),
            ("arguments=3465034", "arguments=3465033"),
            ("utility=32", "utility=33"),
            ("return_bytes=1048537", "return_bytes=1048538"),
            ("validators=4 fee=", "validators=3 fee="), ("status=Rejected", "status=Applied"),
            (f"tx={11:064x}", f"tx={13:064x}"), ("height=5", "height=7"),
            ("method=tick", "method=other"), ("fee=1", "fee=0"), ("gas=100", "gas=101"),
            ("principal=10 fee=1.005", "principal=10 fee=1.006"),
            ("KOTODAMA_REPLAYED", "NO_REPLAY"), ("principal=10", "principal=9"),
            (f"tx={35:064x} height=17 tip", f"tx={15:064x} height=17 tip"), ("tip=19", "tip=18"),
            ("principal=0", "principal=10"), ("unused=499.995", "unused=500"),
            ("limit=501", "limit=500"), ("height=18 tip=19", "height=19 tip=19"),
            ("KOTODAMA_REPLAYED method=release_if_ready", "MISSING"),
            ("fee=1.005 gas=100", "fee=501.00005 gas=10000001"),
            ("KOTODAMA_SETTLED method=hajimari", "KOTODAMA_SETTLED malformed\nKOTODAMA_SETTLED method=hajimari"),
        ]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                gate.validate("core_api", {COUNTER, gate.PAID, gate.DELAYED}, log.replace(before, after), IMAGE)

    def test_delayed_call_heights_leave_room_for_genesis_and_deployment(self):
        marker = f"---- {gate.DELAYED} stdout ----"
        prefix, capture = transcript().split(marker)
        selected = {COUNTER, gate.PAID, gate.DELAYED}

        def at(height):
            delayed = capture.replace("height=5", f"height={height}").replace("height=6", f"height={height + 1}")
            return prefix + marker + delayed.replace("baseline=5", f"baseline={height}")

        for height in (5, 31):
            with self.subTest(baseline=height):
                gate.validate("core_api", selected, at(height), IMAGE)
        for height in (2, 3, 4, 32):
            with self.subTest(baseline=height), self.assertRaises(ValueError):
                gate.validate("core_api", selected, at(height), IMAGE)

    def test_paid_calls_allow_time_for_finalized_setup(self):
        selected = {COUNTER, gate.PAID, gate.DELAYED}
        original = transcript()
        for prefix, method, lower, upper in (
            ("KOTODAMA", "hajimari", 5, 5),
            ("KOTODAMA", "open_escrow", 16, 16),
            ("ESCROW_REFUND", "open_escrow", 9, 10),
        ):
            marker = f"{prefix}_SETTLED method={method} "
            line, = (row for row in original.splitlines() if row.startswith(marker))
            self.assertIn(f"height={upper} ", line)

            def at(height):
                return original.replace(line, line.replace(f"height={upper} ", f"height={height} "))

            for height in range(lower, upper + 1):
                with self.subTest(network=prefix, method=method, height=height):
                    gate.validate("core_api", selected, at(height), IMAGE)
            with self.subTest(network=prefix, method=method), self.assertRaises(ValueError):
                gate.validate("core_api", selected, at(lower - 1), IMAGE)

        # Move the last driver call one block later. Escrow preparation must
        # still follow it, even when the absolute height of open_escrow is 16.
        shifted = original.replace("height=8 status=Rejected", "height=9 status=Rejected", 1)
        self.assertNotEqual(shifted, original)
        with self.assertRaises(ValueError):
            gate.validate("core_api", selected, shifted, IMAGE)

    def test_delayed_and_ordinary_driver_charges_must_agree(self):
        selected = {COUNTER, gate.PAID, gate.DELAYED}
        original = transcript()

        def reprice(text, network, method):
            prefix = f"{network}_SETTLED method={method} "
            line = next(line for line in text.splitlines() if line.startswith(prefix))
            updated = line.replace("fee=1.005 gas=100", "fee=1.00505 gas=101")
            self.assertNotEqual(updated, line)
            text = text.replace(line, updated, 1)
            if (network, method) == ("DELAYED", "tick"):
                # Keep all five stopped stores consistent with the altered charge.
                self.assertEqual(text.count("fee=1.005 pending=2,1"), 5)
                text = text.replace("fee=1.005 pending=2,1", "fee=1.00505 pending=2,1")
            return text

        for method in ("hajimari", "tick"):
            for network in ("KOTODAMA", "DELAYED"):
                changed = reprice(original, network, method)
                with self.subTest(network=network, method=method), self.assertRaisesRegex(
                    ValueError, "driver charges differ"
                ):
                    gate.validate("core_api", selected, changed, IMAGE)
            # Neither a fixed price nor the second tick's different state is the reference.
            matched = reprice(reprice(original, "KOTODAMA", method), "DELAYED", method)
            gate.validate("core_api", selected, matched, IMAGE)

    def test_delayed_tick_requires_verified_image_and_matching_local_execution(self):
        log = transcript()
        selected = {COUNTER, gate.PAID, gate.DELAYED}
        gate.validate("core_api", selected, log, IMAGE)
        for before, after in [
            (gate.DELAYED + " stdout", "wrong stdout"),
            ("DELAYED_SETTLED", "malformed"),
            ("DELAYED_TICK image=" + IMAGE, "DELAYED_TICK image=" + "ab" * 32),
            ("role=observer", "role=validator"), ("pending=2,1", "pending=1,1"),
            ("observer_pid=10", "observer_pid=0"), ("held_ms=1000", "held_ms=999"),
            ("held_ms=1000", "held_ms=60000"), ("resumed_bytes=124", "resumed_bytes=123"),
            ("exits=5", "exits=4"), ("baseline=5", "baseline=4"),
            (f"peer={611:064x}", f"peer={613:064x}"), (f"peer={619:064x}", f"peer={621:064x}"),
            (f"block={605:064x}", f"block={623:064x}"), (f"context={607:064x}", f"context={625:064x}"),
            (f"genesis={609:064x}", f"genesis={627:064x}"), ("fee=1.005 pending", "fee=1.006 pending"),
            ("DELAYED_STORE", "DELAYED_STORE\nDELAYED_STORE"),
        ]:
            changed = log.replace(before, after, 1)
            self.assertNotEqual(log, changed)
            with self.subTest(before=before), self.assertRaises(ValueError):
                gate.validate("core_api", selected, changed, IMAGE)
        for other in [f"{601:064x}", f"{35:064x}", "a1" * 32]:
            with self.subTest(reuse=other), self.assertRaises(ValueError):
                gate.validate("core_api", selected, log.replace(f"{603:064x}", other), IMAGE)

    def test_counter_pair_follows_finalized_witness_upload_registration_and_deployment(self):
        log = transcript()
        planned = {COUNTER, gate.PAID, gate.DELAYED}
        first, second = [line for line in log.splitlines() if line.startswith("KOTODAMA_COUNTER")]
        # One upload permits the calls at heights 6 and 7. Allow additional chunks.
        for height in (6, 9):
            with self.subTest(valid=height):
                valid = log.replace(first, first.replace("height=6", f"height={height}"))
                valid = valid.replace(second, second.replace("height=11", f"height={height + 1}"))
                self.assertEqual(gate.validate("core_api", planned, valid, IMAGE), 5)
        for height in range(2, 6):
            altered = log.replace(first, first.replace("height=6", f"height={height}"))
            self.assertNotEqual(log, altered)
            with self.subTest(early=height), self.assertRaises(ValueError):
                gate.validate("core_api", planned, altered, IMAGE)

    def test_counter_requires_two_fresh_same_block_pairs_in_the_right_test(self):
        self.assertIn(COUNTER, gate.SCENARIOS["core_api"])
        log = transcript()
        first, second = [line for line in log.splitlines() if line.startswith("KOTODAMA_COUNTER")]
        planned = {COUNTER, gate.PAID, gate.DELAYED}
        gate.validate("core_api", planned, log, IMAGE)
        # A successful paid case or a different test printing the same rows cannot substitute.
        paid_only = log.replace(summary(COUNTER, gate.PAID, gate.DELAYED), summary(gate.PAID, gate.DELAYED))
        with self.subTest("missing counter selector"), self.assertRaises(ValueError):
            gate.validate("core_api", {gate.PAID, gate.DELAYED}, paid_only, IMAGE)
        for before, after in [
            (first, ""), (second, ""), (first, first + "\n" + first),
            (first, "KOTODAMA_COUNTER malformed\n" + first),
            (first + "\n" + second, second + "\n" + first),
            (f"---- {COUNTER} stdout ----", "---- unrelated stdout ----"),
            (second, "---- unrelated stdout ----\n" + second),
            ("a1" * 32, "b3" * 32), ("c5" * 32, "a1" * 32), ("d7" * 32, f"{11:064x}"),
            ("a1" * 32, "A1" * 32), ("b3" * 32, "b2" * 32), ("c5" * 32, "c5" * 31),
            ("alice=", "bob="), ("keys=7,7", "keys=7,8"), ("keys=8,9", "keys=9,8"),
            ("values=8,8", "values=3,5"), ("values=11,13", "values=13,11"),
            (first, first.replace("height=6", "height=1")),
            # Only change the counter record. Refund receipts also contain height 11.
            *((second, second.replace("height=11", f"height={height}"))
              for height in (6, 4, 3, "011", "１１", 2**64)),
            (first, first.replace("validators=4", "validators=3")), (second, second + " extra"),
        ]:
            altered = log.replace(before, after)
            self.assertNotEqual(log, altered)
            with self.subTest(before=before, after=after), self.assertRaises(ValueError):
                gate.validate("core_api", planned, altered, IMAGE)

    def test_escrow_replay_requires_the_quoted_limit_and_ordered_marked_receipts(self):
        log = transcript()
        first = log.index("KOTODAMA_SETTLED")
        replay = log.index("KOTODAMA_REPLAYED")
        closing = log.rindex("\nsuccesses:")
        for altered in [
            log.replace("limit=501 unused=499.995", "limit=502 unused=500.995"),
            log.replace("limit=501 unused=499.995", "limit=500 unused=498.995"),
            log.replace("height=19", "height=33").replace("tip=19", "tip=33"),
            log[:first] + log[replay:closing] + "\n" + log[first:replay] + log[closing:],
            log.replace(f"tx={11:064x}", f"tx={10:064x}"),
            log.replace("gas=100", "gas=１００"),
            log.replace("fee=1.005", "fee=01.0050"),
            log.replace("height=5", "height=05", 1),
            log.replace("limit=501 ", "limit=501.0 "),
            log.replace("unused=499.995", "unused=499.9950"),
        ]:
            self.assertNotEqual(log, altered)
            with self.subTest(altered=altered), self.assertRaises(ValueError):
                gate.validate("core_api", {COUNTER, gate.PAID, gate.DELAYED}, altered, IMAGE)
        for gas, fee, unused in [(1, "1.00005", "499.99995"), (gate.GAS_LIMIT, "501", "0")]:
            edge = (log.replace("gas=100", f"gas={gas}").replace("fee=1.005", f"fee={fee}")
                    .replace("unused=499.995", f"unused={unused}")
                    .replace("height=19", "height=32").replace("tip=19", "tip=32"))
            gate.validate("core_api", {COUNTER, gate.PAID, gate.DELAYED}, edge, IMAGE)

    def test_paid_refund_requires_both_restarts_and_four_distinct_matching_stores_per_flow(self):
        text = transcript()
        planned = {COUNTER, gate.PAID, gate.DELAYED}
        gate.validate("core_api", planned, text, IMAGE)
        escrow = [line for line in text.splitlines() if line.startswith("ESCROW_")]
        self.assertEqual(len(escrow), 19)
        for line in escrow:
            for replacement in ["", line + "\n" + line, line + " extra", "noise " + line]:
                with self.subTest(line=line, replacement=replacement), self.assertRaises(ValueError):
                    gate.validate("core_api", planned, text.replace(line, replacement, 1), IMAGE)
        for old, new in [
            ("exits=4", "exits=3"), ("exits=1", "exits=0"), ("rows=3", "rows=2"),
            ("ESCROW_RESTART method=refund", "ESCROW_RESTART method=release_if_ready"),
            (f"peer={301:064x}", f"peer={303:064x}"), (f"peer={201:064x}", f"peer={200:064x}"),
            (f"block={501:064x}", f"block={503:064x}"), (f"deposit={123:064x}", f"deposit={35:064x}"),
            (f"close={125:064x}", f"close={127:064x}"), (f"retry={127:064x}", f"retry={125:064x}"),
            ("genesis=" + "37" * 32, "genesis=" + "15" * 32),
            ("principal=3", "principal=10"), ("principal=3", "principal=03"),
            ("tip=13", "tip=12"), ("height=13", "height=14"),
            ("ESCROW_REFUND_SETTLED method=refund", "ESCROW_REFUND_SETTLED method=release_if_ready"),
            ("ESCROW_REFUND_REPLAYED method=refund", "ESCROW_REFUND_REPLAYED method=deposit"),
            (f"tx={121:064x}", f"tx={11:064x}"), (f"tx={121:064x}", "tx=" + "a1" * 32),
            (f"tx={121:064x}", f"tx={120:064x}"), ("height=10", "height=11"),
            ("height=13 status=Rejected", "height=13 status=Applied"),
            ("height=13 status=Rejected validators=4 fee=1.005", "height=13 status=Rejected validators=4 fee=1"),
            ("principal=3 fee=1.005", "principal=3 fee=1.00005"),
            ("principal=3 fee=1.005 limit=501 unused=499.995", "principal=3 fee=1.005 limit=502 unused=500.995"),
        ]:
            altered = text.replace(old, new, 1)
            self.assertNotEqual(altered, text)
            with self.subTest(old=old, new=new), self.assertRaises(ValueError):
                gate.validate("core_api", planned, altered, IMAGE)
        for changed in [
            text.replace(escrow[0], "TEMP").replace(escrow[8], escrow[0]).replace("TEMP", escrow[8]),
            text.replace(escrow[2], "TEMP").replace(escrow[12], escrow[2]).replace("TEMP", escrow[12]),
            text.replace("37" * 32, "15" * 32),
            text.replace("height=13", "height=33").replace("tip=13", "tip=33"),
            text.replace(escrow[-1], "").replace(f"---- {COUNTER} stdout ----",
                                                 f"---- {COUNTER} stdout ----\n{escrow[-1]}"),
            text.replace(escrow[0], "").replace(escrow[1], escrow[0] + "\n" + escrow[1]),
            text.replace(escrow[-1], "").replace(escrow[-2], escrow[-1] + "\n" + escrow[-2]),
            text.replace(f"tx={123:064x}", f"tx={35:064x}").replace(f"deposit={123:064x}", f"deposit={35:064x}"),
        ]:
            self.assertNotEqual(changed, text)
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                gate.validate("core_api", planned, changed, IMAGE)

    def test_the_deposit_alone_does_not_establish_release_and_rollback(self):
        log = transcript().split("KOTODAMA_REPLAYED", 1)[0]
        log += f"KOTODAMA_REPLAYED method=deposit tx={35:064x} height=17 tip=19 principal=10 fee=1.005"
        with self.assertRaises(ValueError):
            gate.validate("core_api", {COUNTER, gate.PAID, gate.DELAYED}, log + summary(COUNTER, gate.PAID, gate.DELAYED), IMAGE)

    def test_paid_evidence_belongs_to_one_selected_capture(self):
        text = transcript()
        header = f"---- {gate.PAID} stdout ----"
        wrong = "---- unrelated stdout ----"
        marker = "KOTODAMA_DRIVER"
        for altered in (
            text.replace(header, ""),
            text.replace(header, wrong),
            text.replace(header, header + "\n" + header),
            text.replace(header + "\n", "").replace(marker, header + "\n" + marker),
            text.replace("KOTODAMA_SETTLED", wrong + "\nKOTODAMA_SETTLED", 1),
            text.replace("KOTODAMA_REPLAYED", wrong + "\nKOTODAMA_REPLAYED", 1),
            text.replace("successes:", "successes:\nsuccesses:", 1),
        ):
            self.assertNotEqual(altered, text)
            with self.subTest(altered=altered), self.assertRaises(ValueError):
                gate.validate("core_api", {COUNTER, gate.PAID, gate.DELAYED}, altered, IMAGE)

    def test_missing_or_ignored_processes_do_not_qualify(self):
        lines = "test first ... WARN peer startup\nok\ntest second ... ok\nsuccesses:\n"
        held = "observer_transport_hold_preserves_signed_rs16_custody_and_paid_finality"
        first = "four_validators_commit_a_transaction"
        leader = "a_crashed_leader_is_replaced"
        restart = "validators_restart_one_and_all"
        planned = {first, leader, restart, held}
        closing = summary(first, leader, restart, held)
        exits = (f"---- {first} stdout ----\nSUMERAGI_CLEAN_EXITS 4\n"
                 f"---- {leader} stdout ----\nSUMERAGI_CLEAN_EXITS 4\n"
                 f"---- {restart} stdout ----\nSUMERAGI_CLEAN_EXITS 9\n"
                 f"---- {held} stdout ----\n")
        delay = ("RS16_TRANSPORT_HOLD height=3 held_ms=1000 observer_pid=10 admitted_rows=3 audit_lines=10\n"
                 "RS16_TRANSPORT_HOLD_CLEAN_EXITS 5\n")
        for bad in ["", delay * 2, delay.replace("1000", "999"), delay.replace("height=3", "height=2"),
                    delay.replace("admitted_rows=3", "admitted_rows=0"), delay.replace("EXITS 5", "EXITS 4"),
                    delay.replace("audit_lines=10", "audit_lines=0"), delay.replace("pid=10", "pid=0"),
                    delay.replace("audit_lines=10", "audit_lines=4"),
                    delay.replace("audit_lines=10", "audit_lines=3"),
                    delay.replace("audit_lines=10", "audit_lines=1"),
                    delay.replace("held_ms=1000", "held_ms=60000"),
                    delay.replace("pid=10", f"pid={2**32}"), delay.replace("pid=10", "pid=010"),
                    delay.replace("height=3", f"height={2**64}"),
                    delay.replace("audit_lines=10", f"audit_lines={2**64}")]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                gate.validate("sumeragi", planned, lines + exits + bad + closing)
        boundary = (delay.replace("audit_lines=10", "audit_lines=5")
                    .replace("held_ms=1000", "held_ms=59999")
                    .replace("pid=10", f"pid={2**32 - 1}"))
        gate.validate("sumeragi", planned, lines + exits + boundary + closing)
        exits += delay
        gate.validate("sumeragi", planned, lines + exits + closing)
        swapped = exits.replace(f"---- {restart} stdout ----", "---- swapped stdout ----")
        swapped = swapped.replace(f"---- {first} stdout ----", f"---- {restart} stdout ----")
        swapped = swapped.replace("---- swapped stdout ----", f"---- {first} stdout ----")
        for invalid in [lines + exits, lines + closing, lines + exits * 2 + closing,
                        lines + exits + closing.replace("0 ignored", "1 ignored"),
                        lines + exits + closing.replace("4 passed", "1 passed"),
                        lines + exits.replace(leader, restart) + closing,
                        lines + exits.replace(held, first) + closing,
                        lines + swapped + closing,
                        lines + exits.replace("RS16_TRANSPORT_HOLD_CLEAN_EXITS",
                                              "---- unrelated stdout ----\nRS16_TRANSPORT_HOLD_CLEAN_EXITS") + closing,
                        lines + exits + summary(first, first, restart, held),
                        lines + exits + "skipping network startup" + closing]:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                gate.validate("sumeragi", planned, invalid)
        with patch.object(gate.subprocess, "check_output", return_value=listing("only_one")):
            with self.assertRaisesRegex(ValueError, "no test found"):
                gate.suite("core_api", Path("binary"), {}, Path("."))

    def test_cargo_target_sources_exist_for_every_selected_binary(self):
        names = set(gate.SCENARIOS) | {"koto", "iroha3d", "kagami"}
        paths = set()
        for name in names:
            with self.subTest(name=name):
                kind, path = gate.cargo_target(name)
                self.assertIn(kind, {"bin", "test", "lib"})
                self.assertTrue(path.is_file(), path)
                self.assertNotIn(path, paths)
                paths.add(path)
        with self.assertRaises(ValueError):
            gate.cargo_target("ivm_group_unrecognized")

    def test_cli_smoke_binds_the_actual_compiler_used_by_the_cargo_test(self):
        self.assertIn("--test cli_smoke", gate.TEST_ARGS)
        self.assertIn("-p ivm_abi", gate.TEST_ARGS)
        self.assertEqual(gate.cargo_target("cli_smoke"),
                         ("test", gate.ROOT / "crates/kotodama_toolchain/tests/cli_smoke.rs"))
        with TemporaryDirectory() as temp, patch.object(gate.subprocess, "check_output") as cargo:
            target = Path(temp).resolve()
            (target / "debug").mkdir()
            child = target / "debug" / "koto"
            smoke = target / "debug" / "cli_smoke"
            unit = target / "debug" / "koto-tests"
            for binary in (smoke, child, unit):
                binary.write_bytes(binary.name.encode())

            def row(name, path, test):
                kind, source = gate.cargo_target(name)
                return json.dumps({
                    "reason": "compiler-artifact",
                    "target": {"name": name, "kind": [kind], "src_path": str(source)},
                    "profile": {"test": test}, "executable": str(path), "filenames": [str(path)],
                }).encode() + b"\n"

            cases = row("cli_smoke", smoke, True) + row("koto", unit, True)
            compiler = row("koto", child, False)
            required = {"cli_smoke", "koto"}
            cargo.return_value = cases + compiler
            self.assertEqual(gate.programs(["cargo"], gate.TEST_ARGS, target, required),
                             {"cli_smoke": smoke, "koto": unit, "test-bin/koto": child})
            cargo.return_value = row("cli_smoke", smoke, True) + compiler
            self.assertEqual(gate.programs(["cargo"], gate.TEST_ARGS, target, {"cli_smoke"}),
                             {"cli_smoke": smoke, "test-bin/koto": child})
            for invalid in (b"", compiler * 2, row("koto", unit, False),
                            row("koto", child, True), row("koto", child, 0),
                            compiler.replace(b"koto.rs", b"other.rs")):
                with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                    cargo.return_value = cases + invalid
                    gate.programs(["cargo"], gate.TEST_ARGS, target, required)

    def test_cargo_record_binds_target_source_kind_and_executable(self):
        with TemporaryDirectory() as temp:
            target = Path(temp).resolve()
            deploy = target / "deploy"
            deploy.mkdir()
            binary = deploy / "koto"
            binary.write_bytes(b"koto")
            alias = deploy / "alias"
            alias.symlink_to(binary)
            other = deploy / "kagami"
            other.write_bytes(b"kagami")
            source = str(gate.ROOT / "crates/kotodama_toolchain/src/bin/koto.rs")
            target_info = {"name": "koto", "kind": ["bin"], "src_path": source}
            for test in (True, False):
                args = gate.TEST_ARGS if test else gate.BIN_ARGS
                profile = {"opt_level": "3", "debug_assertions": False, "test": test}
                message = {"reason": "compiler-artifact", "executable": str(binary),
                           "target": target_info, "profile": profile, "filenames": [str(binary)]}
                with patch.object(gate.subprocess, "check_output") as cargo:
                    cargo.return_value = json.dumps(message).encode()
                    self.assertEqual(gate.programs(["cargo"], args, target, {"koto"}), {"koto": binary})
                    for key, change in [
                        ("foreign source", {"target": {**target_info, "src_path": source + ".copy"}}),
                        ("absent source", {"target": {"name": "koto", "kind": ["bin"]}}),
                        ("wrong kind", {"target": {**target_info, "kind": ["example"]}}),
                        ("non-boolean profile", {"profile": {**profile, "test": int(test)}}),
                        ("different executable", {"executable": str(other)}),
                        ("missing output", {"filenames": []}),
                        ("aliased output", {"executable": str(alias), "filenames": [str(alias)]}),
                    ]:
                        with self.subTest(test=test, key=key), self.assertRaises(ValueError):
                            cargo.return_value = json.dumps({**message, **change}).encode()
                            gate.programs(["cargo"], args, target, {"koto"})
                    with self.subTest(test=test, key="duplicate field"), self.assertRaises(ValueError):
                        cargo.return_value = b'{"target": {}, ' + json.dumps(message).encode()[1:]
                        gate.programs(["cargo"], args, target, {"koto"})

    def test_two_cargo_targets_cannot_reuse_one_executable(self):
        with TemporaryDirectory() as temp:
            target = Path(temp).resolve()
            for testing, names in ((False, ("koto", "kagami")), (True, ("ivm", "iroha_core"))):
                folder = target / ("debug" if testing else "deploy")
                folder.mkdir()
                first, second = (folder / name for name in names)
                first.write_bytes(b"same")
                second.write_bytes(b"same")
                alias = folder / "hardlink"
                alias.hardlink_to(first)

                def row(name, binary):
                    kind, source = gate.cargo_target(name)
                    return json.dumps({
                        "reason": "compiler-artifact",
                        "target": {"name": name, "kind": [kind], "src_path": str(source)},
                        "profile": {"test": testing, "opt_level": "3", "debug_assertions": False},
                        "executable": str(binary), "filenames": [str(binary)],
                    }).encode() + b"\n"

                args = gate.TEST_ARGS if testing else gate.BIN_ARGS
                with patch.object(gate.subprocess, "check_output") as cargo:
                    cargo.return_value = row(names[0], first) + row(names[1], second)
                    self.assertEqual(gate.programs(["cargo"], args, target, set(names)),
                                     {names[0]: first, names[1]: second})
                    for path in (first, alias):
                        with (self.subTest(testing=testing, name=path.name),
                              self.assertRaisesRegex(ValueError, "executable")):
                            cargo.return_value = row(names[0], first) + row(names[1], path)
                            gate.programs(["cargo"], args, target, set(names))

    def test_build_discovery_requires_fresh_unambiguous_cargo_selection(self):
        with TemporaryDirectory() as temp:
            target = Path(temp).resolve()
            binary = target / "koto"
            binary.write_bytes(b"koto")
            self.assertEqual(len(gate.digest(binary)), 64)
            message = {"reason": "compiler-artifact", "executable": str(binary),
                       "filenames": [str(binary)], "profile": {"test": True},
                       "target": {"name": "koto", "kind": ["bin"],
                                  "src_path": str(gate.ROOT / "crates/kotodama_toolchain/src/bin/koto.rs")}}
            row = json.dumps(message).encode() + b"\n"
            with patch.object(gate.subprocess, "check_output", return_value=row) as cargo:
                self.assertEqual(gate.programs([], "test --locked", target, {"koto"}), {"koto": binary})
                with self.assertRaises(ValueError):
                    gate.programs([], "build --locked", target, {"koto"})
                with self.assertRaises(ValueError):
                    gate.programs([], "test --locked", target / "foreign", {"koto"})
                cargo.return_value = row * 2
                with self.assertRaises(ValueError):
                    gate.programs([], "test --locked", target, {"koto"})


if __name__ == "__main__":
    unittest.main()
