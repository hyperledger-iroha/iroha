"""Negative controls for the Kotodama qualification evidence checks."""
import hashlib
import json
import os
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
    def unit(kind, name, *goals):
        return {"kind": kind, "name": name, "obligations": [
            {"id": f"Drain::{name}/{goal}/{index}", "kind": goal,
             "status": "proved", "certificate": {"nodes": 3}}
            for index, goal in enumerate(goals)
        ]}

    return {
        "schema": "iroha.proof_report.v1", "specified": True, "proved": True,
        "subject": {"name": "Drain", "image_hash": IMAGE, "require_coverage": True,
                    "host_profile": "iroha.ivm.c10.v1", "compiler_policy": POLICY,
                    "queued_ledger": False, "invariant_scope": "fresh_only",
                    "imports": [], "callees": [], "artifact_hex": ARTIFACT.hex()},
        "totals": {"proved": 6, "refuted": 0, "unknown": 0, "unsupported": 0},
        "entries": [{"kind": kind, "name": name, "source_obligations": 1,
                     "bytecode_obligations": 1, "success": "model", "nontrivial_ensures": 1,
                     "implicit_faults": True}
                    for kind, name in [("hajimari", "hajimari"), ("kotoage", "tick")]],
        "units": [
            unit("progress", "finishes", "driver-return", "progress"),
            unit("hajimari", "hajimari", "ensures"), unit("kotoage", "tick", "ensures"),
            unit("bytecode", "hajimari", "bytecode"), unit("bytecode", "tick", "bytecode"),
        ],
        "checkers": [
            {"name": "lean", "status": "checked"},
            {"name": "kotodama-kernel", "status": "checked"},
            {"name": "ivm-bytecode", "status": "checked", "functions": {"total": 2, "validated": 2}},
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


def summary(*names):
    listed = "\n".join(f"    {name}" for name in names)
    return (f"\nsuccesses:\n{listed}\n\ntest result: ok. {len(names)} passed; 0 failed; "
            "0 ignored; 0 measured; 5 filtered out; finished in 0.01s\n")


def transcript():
    rows = [f"test {COUNTER} ... ok", f"test {gate.PAID} ... ok", "", "successes:", "",
            f"---- {COUNTER} stdout ----",
            f"KOTODAMA_COUNTER height=4 alice={'a1' * 32} bob={'b3' * 32} keys=7,7 values=8,8 validators=4",
            f"KOTODAMA_COUNTER height=11 alice={'c5' * 32} bob={'d7' * 32} keys=8,9 values=11,13 validators=4",
            f"---- {gate.PAID} stdout ----"]
    rows.append(f"KOTODAMA_PROFILE abi={ABI} schedule={SCHEDULE} policy={POLICY} transfer=180 codec=32 "
                f"arguments=3465034 utility=32 return_bytes=1048537 pricing={PRICING}")
    rows.append(f"KOTODAMA_DRIVER image_hash={IMAGE} gas_limit={gate.GAS_LIMIT}")
    for height, (method, status) in enumerate(gate.CHARGES, 2):
        rows.append(f"KOTODAMA_SETTLED method={method} tx={2 * height + 1:064x} height={height} "
                    f"status={status} validators=4 fee=1.005 gas=100")
    for height, method, principal in [(7, "deposit", 10), (8, "release_if_ready", 10),
                                       (9, "release_if_ready", 0)]:
        rows.append(f"KOTODAMA_REPLAYED method={method} tx={2 * height + 1:064x} height={height} tip=9 "
                    f"principal={principal} fee=1.005 limit=501 unused=499.995")
    return "\n".join(rows) + summary(COUNTER, gate.PAID)


class Qualification(unittest.TestCase):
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
        gate.validate("core_api", {COUNTER, gate.PAID}, transcript(), IMAGE)


    def test_publication_checks_exact_bytes_and_rejects_a_cache_hit_under_budget(self):
        for mutation in [None, "image", "leaked", "mismatch", "accepted", "stale advice",
                         "no advice", "seiyaku_name", "code_hash", "abi_hash", "features_bitmap",
                         "duplicate manifest key", "duplicate certificate key"]:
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
                    diagnostic = {"code": "E_OTHER" if mutation == "mismatch" else "E_GAS_BOUND",
                                  "help": "no host or child calls" if mutation == "stale advice"
                                  else "A normal-return bound excludes traps and peak reservations."}
                    if mutation == "no advice":
                        del diagnostic["help"]
                    return gate.subprocess.CompletedProcess(command, 0 if mutation == "accepted" else 8,
                                                           stdout=json.dumps([diagnostic]).encode())

                with patch.object(gate.subprocess, "run", side_effect=run):
                    if mutation:
                        with self.assertRaises(ValueError):
                            gate.publication(Path("koto"), root, {}, IMAGE, receipt)
                    else:
                        self.assertEqual(gate.publication(Path("koto"), root, {}, IMAGE, receipt), 25)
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

    def test_subscription_refusal_and_success_paths_are_required(self):
        required = (
            "subscription_json_distinguishes_document_limit_from_local_refusal",
            "subscription_json_failure_discards_only_the_staged_queue",
            "local_refusal_subscription_usage_arguments_defer",
            "local_refusal_subscription_metadata_readings_defer",
            "subscription_bill_fixed_plan_transfers_and_reschedules",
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
            def run(command, **kwargs):
                self.assertIn("--test-threads=1", command)
                self.assertEqual(kwargs["cwd"], gate.ROOT / "crates/ivm")
                kwargs["stdout"].write(summary("kotodama_call_facts::one"))

            root = Path(temp)
            selected = "kotodama_call_facts::one: test\n"
            inventory = selected + "ignored: test\n" + "".join(f"other{i}: test\n" for i in range(4))
            with (patch.object(gate.subprocess, "check_output",
                               side_effect=[selected, inventory, "ignored: test\n"]),
                  patch.object(gate.subprocess, "run", side_effect=run)):
                self.assertEqual(gate.suite("ivm_group_04", Path("binary"), {}, root), 1)
            self.assertEqual(json.loads((root / "ivm_group_04.inventory.json").read_text()), {
                "selected": ["kotodama_call_facts::one"],
                "filtered": ["ignored", "other0", "other1", "other2", "other3"],
                "normally_ignored": ["ignored"],
            })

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
            ("kotodama_toolchain", "koto_test_driver::tests::a_literal_argument_in_one_file"),
        ):
            with self.subTest(name=name):
                self.assertTrue(any(s.startswith(missing) for s in gate.SCENARIOS[name]))
                listing = "".join(f"{s}case: test\n" for s in gate.SCENARIOS[name]
                                  if not s.startswith(missing))
                with patch.object(gate.subprocess, "check_output", return_value=listing):
                    with self.assertRaisesRegex(ValueError, "no test found"):
                        gate.suite(name, Path("binary"), {}, Path("."))

    def test_proof_must_identify_the_actual_compiler_and_driver_source(self):
        with TemporaryDirectory() as temp, patch.object(gate.subprocess, "run"):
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
                for field in [None, "compiler", "source", "source_hash", "graph_hash"]:
                    with self.subTest(field=field):
                        output = root / str(field)
                        output.mkdir()
                        candidate = {**report, "subject": report["subject"].copy()}
                        if field:
                            candidate["subject"][field] = "other.ko" if field == "source" else "ab" * 32
                        (output / "driver.proof.json").write_text(json.dumps(candidate))
                        if field:
                            with self.assertRaisesRegex(ValueError, "proof inputs"):
                                gate.prove(compiler, output, {})
                        else:
                            self.assertEqual(gate.prove(compiler, output, {}),
                                             (IMAGE, gate.digest(output / "driver.proof.json")))

    def test_acceptance_binaries_require_the_bundle_deploy_profile(self):
        with TemporaryDirectory() as temp:
            target = Path(temp).resolve()
            binary = target / "deploy" / "koto"
            binary.parent.mkdir()
            binary.write_bytes(b"koto")
            profile = {"opt_level": "3", "debug_assertions": False, "test": False}
            message = {"reason": "compiler-artifact", "executable": str(binary),
                       "target": {"name": "koto", "kind": ["bin"]}, "profile": profile}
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
                               {"executable": str(other)}]:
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
            lambda doc: doc["checkers"][-1]["entries"][0].update(upper_bound=True),
        ]:
            candidate = proof()
            change(candidate)
            with self.subTest(change=change), self.assertRaises(ValueError):
                gate.driver_proof(candidate)

    def test_admits_only_distinct_ordered_certified_transactions_and_exact_replay(self):
        log = transcript()
        gate.validate("core_api", {COUNTER, gate.PAID}, log, IMAGE)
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
            (f"tx={5:064x}", f"tx={7:064x}"), ("height=2", "height=4"),
            ("method=tick", "method=other"), ("fee=1", "fee=0"), ("gas=100", "gas=101"),
            ("principal=10 fee=1.005", "principal=10 fee=1.006"),
            ("KOTODAMA_REPLAYED", "NO_REPLAY"), ("principal=10", "principal=9"),
            (f"tx={15:064x} height=7 tip", f"tx={9:064x} height=7 tip"), ("tip=9", "tip=8"),
            ("principal=0", "principal=10"), ("unused=499.995", "unused=500"),
            ("limit=501", "limit=500"), ("height=8 tip=9", "height=9 tip=9"),
            ("KOTODAMA_REPLAYED method=release_if_ready", "MISSING"),
            ("fee=1.005 gas=100", "fee=501.00005 gas=10000001"),
            ("KOTODAMA_SETTLED method=hajimari", "KOTODAMA_SETTLED malformed\nKOTODAMA_SETTLED method=hajimari"),
        ]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                gate.validate("core_api", {COUNTER, gate.PAID}, log.replace(before, after), IMAGE)

    def test_counter_requires_two_fresh_same_block_pairs_in_the_right_test(self):
        self.assertIn(COUNTER, gate.SCENARIOS["core_api"])
        log = transcript()
        first, second = [line for line in log.splitlines() if line.startswith("KOTODAMA_COUNTER")]
        planned = {COUNTER, gate.PAID}
        gate.validate("core_api", planned, log, IMAGE)
        # A successful paid case or a different test printing the same rows cannot substitute.
        paid_only = log.replace(summary(COUNTER, gate.PAID), summary(gate.PAID))
        with self.subTest("missing counter selector"), self.assertRaises(ValueError):
            gate.validate("core_api", {gate.PAID}, paid_only, IMAGE)
        for before, after in [
            (first, ""), (second, ""), (first, first + "\n" + first),
            (first, "KOTODAMA_COUNTER malformed\n" + first),
            (first + "\n" + second, second + "\n" + first),
            (f"---- {COUNTER} stdout ----", "---- unrelated stdout ----"),
            (second, "---- unrelated stdout ----\n" + second),
            ("a1" * 32, "b3" * 32), ("c5" * 32, "a1" * 32), ("d7" * 32, f"{5:064x}"),
            ("a1" * 32, "A1" * 32), ("b3" * 32, "b2" * 32), ("c5" * 32, "c5" * 31),
            ("alice=", "bob="), ("keys=7,7", "keys=7,8"), ("keys=8,9", "keys=9,8"),
            ("values=8,8", "values=3,5"), ("values=11,13", "values=13,11"),
            ("height=4 alice=", "height=1 alice="), ("height=11", "height=4"),
            ("height=11", "height=3"), ("height=11", "height=011"),
            ("height=11", "height=１１"), ("height=11", f"height={2**64}"),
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
            log.replace("height=9", "height=33").replace("tip=9", "tip=33"),
            log[:first] + log[replay:closing] + "\n" + log[first:replay] + log[closing:],
            log.replace(f"tx={5:064x}", f"tx={4:064x}"),
            log.replace("gas=100", "gas=１００"),
            log.replace("fee=1.005", "fee=01.0050"),
            log.replace("height=2", "height=02"),
            log.replace("limit=501 ", "limit=501.0 "),
            log.replace("unused=499.995", "unused=499.9950"),
        ]:
            self.assertNotEqual(log, altered)
            with self.subTest(altered=altered), self.assertRaises(ValueError):
                gate.validate("core_api", {COUNTER, gate.PAID}, altered, IMAGE)
        for gas, fee, unused in [(1, "1.00005", "499.99995"), (gate.GAS_LIMIT, "501", "0")]:
            edge = (log.replace("gas=100", f"gas={gas}").replace("fee=1.005", f"fee={fee}")
                    .replace("unused=499.995", f"unused={unused}")
                    .replace("height=9", "height=32").replace("tip=9", "tip=32"))
            gate.validate("core_api", {COUNTER, gate.PAID}, edge, IMAGE)

    def test_the_deposit_alone_does_not_establish_release_and_rollback(self):
        log = transcript().split("KOTODAMA_REPLAYED", 1)[0]
        log += f"KOTODAMA_REPLAYED method=deposit tx={15:064x} height=7 tip=9 principal=10 fee=1.005"
        with self.assertRaises(ValueError):
            gate.validate("core_api", {COUNTER, gate.PAID}, log + summary(COUNTER, gate.PAID), IMAGE)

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
                gate.validate("core_api", {COUNTER, gate.PAID}, altered, IMAGE)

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
                    delay.replace("audit_lines=10", "audit_lines=0"), delay.replace("pid=10", "pid=0")]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                gate.validate("sumeragi", planned, lines + exits + bad + closing)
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
        with patch.object(gate.subprocess, "check_output", return_value="only_one: test\n"):
            with self.assertRaisesRegex(ValueError, "no test found"):
                gate.suite("core_api", Path("binary"), {}, Path("."))

    def test_build_discovery_requires_fresh_unambiguous_cargo_selection(self):
        with TemporaryDirectory() as temp:
            target = Path(temp).resolve()
            binary = target / "koto"
            binary.write_bytes(b"koto")
            self.assertEqual(len(gate.digest(binary)), 64)
            message = {"reason": "compiler-artifact", "executable": str(binary),
                       "target": {"name": "koto"}, "profile": {"test": True}}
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
