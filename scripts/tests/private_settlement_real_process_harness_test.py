"""Focused tests for the fail-closed private-settlement process harness."""

from __future__ import annotations

import copy
import hashlib
import importlib.util
import io
import json
import re
import sys
import tempfile
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "private_settlement_real_process_harness.py"
SPEC = importlib.util.spec_from_file_location(
    "private_settlement_real_process_harness", SCRIPT
)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)

COMMIT = "a" * 40
HARDWARE = "b" * 64
HARDWARE_PROFILE = "c" * 64
NONCE = "d" * 64


def request_header(
    participants: int = 3,
    *,
    run: int = 0,
) -> dict[str, Any]:
    """Build the common exact fault/leakage request envelope."""

    seeds = list(range(10))
    configuration = MODULE.runner.build_configuration(
        participants,
        seeds=seeds,
        warmups=MODULE.runner.MIN_WARMUPS,
        measured=MODULE.runner.MIN_MEASURED,
    )
    configuration_bytes = (
        json.dumps(configuration, ensure_ascii=False, indent=2, sort_keys=True) + "\n"
    ).encode()
    configuration_sha = hashlib.sha256(configuration_bytes).hexdigest()
    seed = seeds[run % len(seeds)]
    job = {
        "kind": "fault",
        "participants": participants,
        "seed": seed,
        "run": run,
        "configuration_sha256": configuration_sha,
    }
    return {
        "version": MODULE.runner.VERSION,
        "protocol": MODULE.runner.PROTOCOL,
        "request_id": MODULE.runner.object_digest(job),
        "invocation_nonce": NONCE,
        "kind": "fault",
        "commit": COMMIT,
        "hardware_sha256": HARDWARE,
        "hardware_profile_sha256": HARDWARE_PROFILE,
        "configuration_sha256": configuration_sha,
        "participants": participants,
        "participant_visibilities": (
            MODULE.runner.canonical_participant_visibilities(participants)
        ),
        "validators_per_dataspace": 4,
        "global_validators": 4,
        "quorum": "3-of-4",
        "mandatory_signed_rs16_da_rbc": True,
        "minimum_signed_rs16_da_observations": (participants + 1) * 4,
        "authenticated_private_settlement_route_control": True,
        "seed": seed,
        "run": run,
        "configuration": configuration,
        "payload": {},
    }


def fault_request(participants: int = 3, *, run: int = 0) -> dict[str, Any]:
    """Build one exact canonical fault-campaign request."""

    result = request_header(participants, run=run)
    result["kind"] = "fault"
    result["payload"] = {
        "loss_phases": list(MODULE.runner.fault_report.REQUIRED_LOSS_PHASES),
        "loss_percentages": list(
            MODULE.runner.fault_report.REQUIRED_LOSS_PERCENTAGES
        ),
        "phase_cuts": list(MODULE.runner.fault_report.REQUIRED_PHASE_CUTS),
        "crash_boundaries": list(
            MODULE.runner.fault_report.REQUIRED_CRASH_BOUNDARIES
        ),
        "committee_validator_restarts": list(range(participants)),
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
    result["request_id"] = MODULE.runner.object_digest(
        {
            "kind": "fault",
            "participants": participants,
            "seed": result["seed"],
            "run": run,
            "configuration_sha256": result["configuration_sha256"],
        }
    )
    return result


def leakage_request(variant: str = "left") -> dict[str, Any]:
    """Build one exact commit-bound N=3 differential request."""

    result = request_header(3)
    manifest = MODULE.runner.build_canary_manifest(COMMIT)
    canaries = MODULE.runner.canaries_for_variant(manifest, variant)
    commitments = {
        entry["name"]: MODULE.runner.object_digest(entry) for entry in canaries
    }
    result["kind"] = "leakage"
    result["payload"] = {
        "variant": variant,
        "canaries": canaries,
        "canary_commitments": commitments,
        "only_secret_fields_change": True,
        "capture_surfaces": [
            {
                "surface": surface,
                "relative_name": MODULE.runner.SURFACE_FILES[surface],
            }
            for surface in sorted(MODULE.runner.SURFACE_FILES)
        ],
        "traffic_count_channels": list(
            MODULE.runner.leakage_audit.REQUIRED_COUNT_CHANNELS
        ),
    }
    result["request_id"] = MODULE.runner.object_digest(
        {
            "kind": "leakage",
            "participants": 3,
            "seed": result["seed"],
            "run": 0,
            "variant": variant,
            "canary_names": [entry["name"] for entry in canaries],
            "canary_commitments": commitments,
            "configuration_sha256": result["configuration_sha256"],
        }
    )
    return result


def inventory(participants: int) -> list[dict[str, Any]]:
    identities: list[tuple[str, int | None, int | None]] = [
        ("coordinator", None, None)
    ]
    identities.extend(("global_validator", None, ordinal) for ordinal in range(4))
    identities.extend(
        ("dataspace_validator", dataspace, ordinal)
        for dataspace in range(participants)
        for ordinal in range(4)
    )
    return [
        {
            "role": role,
            "dataspace_ordinal": dataspace,
            "validator_ordinal": validator,
            "pid": 10_000 + index,
            "executable_sha256": ("e" if role == "coordinator" else "f") * 64,
            "revision": COMMIT,
            "health_observed": True,
        }
        for index, (role, dataspace, validator) in enumerate(identities)
    ]


def rust_result(bound_request: dict[str, Any], request_sha: str) -> dict[str, Any]:
    participants = bound_request["participants"]
    return {
        "version": 1,
        "protocol": MODULE.runner.PROTOCOL,
        "request_id": bound_request["request_id"],
        "invocation_nonce": bound_request["invocation_nonce"],
        "request_sha256": request_sha,
        "commit": bound_request["commit"],
        "participants": participants,
        "mandatory_signed_rs16_da_rbc": True,
        "signed_rs16_da_observations": (participants + 1) * 4,
        "authenticated_private_settlement_route_control": True,
        "process_inventory": inventory(participants),
        "payload": {},
    }



import private_settlement_attempt_accounting as accounting
import private_settlement_session_semantics as semantics
SOURCE_ROOT = ROOT
RUST_HARNESS = (
    ROOT / "integration_tests/tests/nexus/atomic_private_settlement_real_process_harness.rs"
)


def rust_struct(source: str, name: str) -> tuple[frozenset[str], bool]:
    """Return one Rust struct's named fields and whether it denies unknown JSON fields."""

    match = re.search(
        r"((?:[ \t]*#\[[^\n]*\]\n)*)[ \t]*struct "
        + re.escape(name)
        + r" \{\n(.*?)\n[ \t]*\}",
        source,
        re.DOTALL,
    )
    if match is None:
        raise AssertionError(f"Rust harness no longer defines struct {name}")
    attributes, body = match.groups()
    fields = re.findall(r"^[ \t]*([a-z_][a-z0-9_]*):", body, re.MULTILINE)
    return frozenset(fields), "deny_unknown_fields" in attributes


def rust_configuration_reads(source: str) -> set[tuple[str, str]]:
    """Return every nested embedded-configuration key the Rust request check reads."""

    return set(
        re.findall(
            r'harness_json_object_(?:u64|bool)\(\s*configuration,\s*"(\w+)",\s*"(\w+)",?\s*\)',
            source,
        )
    )


def native_fixture(profile):
    """Synthetic payload-only boundary fixture; not process/capture evidence."""
    request = {'participants': 3, 'payload': {'profile': profile}}
    vector = {'economic_vector_sha256': '8'*64}
    ready = {'process_inventory': inventory(3)}
    stages = (MODULE.runner.benchmark_report.REQUIRED_PRIVATE_STAGES if profile == 'private'
              else ('global_finality', 'end_to_end'))
    payload = {'stages_ms': {name: 5.5 if name == 'end_to_end' else 1.0 for name in stages},
        'proof_bytes': int(profile == 'private'),
        'receipt_bytes': 1, 'storage_growth_bytes': 0, 'finalized_receipt_observed': True,
        'successful_leg_applications': 3, 'each_leg_applied_exactly_once': True,
        'partial_visible_observations': 0, 'partial_spendable_observations': 0,
        'economic_vector_sha256': vector['economic_vector_sha256'],
        'primary_payment_count': 3, 'monetary_movement_count': 4}
    result = {'payload': payload, 'mandatory_signed_rs16_da_rbc': True,
        'authenticated_private_settlement_route_control': True, 'signed_rs16_da_observations': 16,
        'process_inventory': ready['process_inventory']}
    return result, request, ready, vector

class PrivateSettlementRealProcessHarnessTests(unittest.TestCase):
    """Exercise strict request/result bindings without launching Cargo."""

    def test_exact_argument_contract_rejects_reordering_and_extras(self) -> None:
        parsed = MODULE.parse_exact_arguments(
            [
                "--aps-request",
                "request.json",
                "--aps-response",
                "response.json",
                "--aps-evidence-dir",
                "evidence",
            ]
        )
        self.assertEqual(parsed, (Path("request.json"), Path("response.json"), Path("evidence")))
        with self.assertRaisesRegex(MODULE.HarnessError, "expected exactly"):
            MODULE.parse_exact_arguments(
                [
                    "--aps-response",
                    "response.json",
                    "--aps-request",
                    "request.json",
                    "--aps-evidence-dir",
                    "evidence",
                ]
            )
        with self.assertRaisesRegex(MODULE.HarnessError, "expected exactly"):
            MODULE.parse_exact_arguments(
                [
                    "--aps-request",
                    "request.json",
                    "--aps-response",
                    "response.json",
                    "--aps-evidence-dir",
                    "evidence",
                    "extra",
                ]
            )

    def test_capture_stop_rejects_a_child_that_exited_early(self) -> None:
        class ExitedCapture:
            returncode = 0

            @staticmethod
            def poll() -> int:
                return 0

        stderr = io.BytesIO()
        with self.assertRaisesRegex(MODULE.HarnessError, "exited before"):
            MODULE._stop_tcpdump(ExitedCapture(), stderr, Path("unused.stderr"))
        self.assertTrue(stderr.closed)

    def test_tcpdump_statistics_require_captured_packets_and_zero_drops(self) -> None:
        statistics = MODULE._parse_tcpdump_statistics(
            b"tcpdump: listening on lo0\n"
            b"12 packets captured\n"
            b"24 packets received by filter\n"
            b"0 packets dropped by kernel\n"
            b"0 packets dropped by interface\n"
        )
        self.assertEqual(statistics["captured_packets"], 12)
        self.assertEqual(statistics["received_by_filter_packets"], 24)
        self.assertEqual(statistics["drop_counters"], {"interface": 0, "kernel": 0})
        for malformed, message in (
            (
                b"0 packets captured\n0 packets received by filter\n"
                b"0 packets dropped by kernel\n",
                "zero captured",
            ),
            (
                b"1 packet captured\n1 packet received by filter\n"
                b"1 packet dropped by kernel\n",
                "dropped packets",
            ),
            (
                b"1 packet captured\n1 packet received by filter\n",
                "drop statistic",
            ),
            (
                b"1 packet captured\n1 packet received by filter\n"
                b"0 packets dropped by kernel\ntcpdump: late warning\n",
                "continued after",
            ),
        ):
            with self.subTest(message=message):
                with self.assertRaisesRegex(MODULE.HarnessError, message):
                    MODULE._parse_tcpdump_statistics(malformed)

    def test_capture_stop_parses_the_final_child_statistics(self) -> None:
        class RunningCapture:
            returncode: int | None = None

            def poll(self) -> None:
                return None

            def send_signal(self, sent: int) -> None:
                self.sent = sent

            def wait(self, timeout: float) -> int:
                self.returncode = 0
                return 0

        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "tcpdump.stderr"
            stream = path.open("xb")
            stream.write(
                b"4 packets captured\n8 packets received by filter\n"
                b"0 packets dropped by kernel\n"
            )
            capture = RunningCapture()
            statistics = MODULE._stop_tcpdump(capture, stream, path)
            self.assertEqual(statistics["captured_packets"], 4)
            self.assertEqual(capture.sent, MODULE.signal.SIGINT)
            self.assertTrue(stream.closed)

    def test_complete_raw_capture_is_scanned_before_filtering(self) -> None:
        canaries = [{"name": "memo", "kind": "text", "value": "raw-secret"}]
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "capture.pcap"
            path.write_bytes(b"pcap-header-and-public-packets")
            binding = MODULE._scan_raw_capture(path, canaries)
            self.assertEqual(binding["bytes"], path.stat().st_size)
            path.write_bytes(b"unrelated-loopback-payload-raw-secret-hidden")
            with self.assertRaisesRegex(MODULE.HarnessError, "contains planted canaries"):
                MODULE._scan_raw_capture(path, canaries)

    def test_exact_zero_observations_reject_boolean_aliases(self) -> None:
        self.assertTrue(MODULE._exact_integer(0, 0))
        self.assertFalse(MODULE._exact_integer(False, 0))
        self.assertFalse(MODULE._exact_integer(0.0, 0))

    def test_all_release_participant_shapes_validate_deterministically(self) -> None:
        for participants in MODULE.runner.PARTICIPANTS:
            for run in range(10):
                fixture = fault_request(participants, run=run)
                self.assertEqual(MODULE.validate_request(copy.deepcopy(fixture)), fixture)
        for variant in ("left", "right"):
            fixture = leakage_request(variant)
            self.assertEqual(MODULE.validate_request(copy.deepcopy(fixture)), fixture)

    def test_primary_visibility_profile_fails_closed_on_every_shape_change(self) -> None:
        canonical = ["public", "restricted", "restricted"]
        fixture = fault_request(3)
        self.assertEqual(fixture["participant_visibilities"], canonical)
        self.assertEqual(
            fixture["configuration"]["participant_visibilities"], canonical
        )

        factories = (fault_request, leakage_request)
        for factory in factories:
            missing = factory()
            del missing["participant_visibilities"]
            with self.assertRaisesRegex(MODULE.HarnessError, "fields mismatch"):
                MODULE.validate_request(missing)

            malformed = factory()
            malformed["participant_visibilities"] = "public,restricted,restricted"
            with self.assertRaisesRegex(MODULE.HarnessError, "visibility profile"):
                MODULE.validate_request(malformed)

            for substituted in (
                ["restricted", "public", "restricted"],
                ["public", "confidential", "restricted"],
                ["restricted", "restricted", "restricted"],
            ):
                changed = factory()
                changed["participant_visibilities"] = substituted
                with self.assertRaisesRegex(MODULE.HarnessError, "visibility profile"):
                    MODULE.validate_request(changed)

        for malformed_participants in (True, 3.0, "3"):
            changed = fault_request(3)
            changed["participants"] = malformed_participants
            with self.assertRaisesRegex(MODULE.HarnessError, "participant count"):
                MODULE.validate_request(changed)

    def test_embedded_visibility_profile_cannot_be_removed_or_substituted(self) -> None:
        for factory in (fault_request, leakage_request):
            missing = factory()
            del missing["configuration"]["participant_visibilities"]
            with self.assertRaisesRegex(MODULE.HarnessError, "not the canonical"):
                MODULE.validate_request(missing)

            for substituted in (
                "public,restricted,restricted",
                ["restricted", "public", "restricted"],
                ["public", "confidential", "restricted"],
                ["restricted", "restricted", "restricted"],
            ):
                changed = factory()
                changed["configuration"]["participant_visibilities"] = substituted
                with self.assertRaisesRegex(MODULE.HarnessError, "not the canonical"):
                    MODULE.validate_request(changed)

    def test_unsupported_kinds_fail_before_execution(self) -> None:
        unknown = fault_request()
        unknown["kind"] = "unknown"
        with self.assertRaisesRegex(MODULE.HarnessError, "fault and leakage"):
            MODULE.validate_request(unknown)

    def test_leakage_request_rejects_canary_or_topology_substitution(self) -> None:
        malformed = leakage_request()
        malformed["payload"]["canaries"][0]["value"] = "substituted"
        with self.assertRaisesRegex(MODULE.HarnessError, "commit-bound canary"):
            MODULE.validate_request(malformed)
        wrong_topology = leakage_request()
        wrong_topology["run"] = 1
        with self.assertRaisesRegex(MODULE.HarnessError, "primary differential"):
            MODULE.validate_request(wrong_topology)

    def test_each_profile_requires_its_exact_stage_inventory(self) -> None:
        for profile in MODULE.runner.PROFILES:
            result, request, ready, vector = native_fixture(profile)
            semantics.native_payload(result, request, ready, vector)
            result['payload']['stages_ms'] = {'end_to_end': 1.0}
            with self.assertRaisesRegex(semantics.control.SessionProtocolError, 'native benchmark stages'):
                semantics.native_payload(result, request, ready, vector)

    def test_configuration_job_and_hardware_bindings_reject_substitution(self) -> None:
        malformed = fault_request()
        malformed["hardware_profile_sha256"] = "0" * 64
        with self.assertRaisesRegex(MODULE.HarnessError, "must be non-zero"):
            MODULE.validate_request(malformed)
        configuration = fault_request()
        configuration["configuration"]["participants"] = 4
        with self.assertRaisesRegex(MODULE.HarnessError, "not the canonical"):
            MODULE.validate_request(configuration)
        rayon_width = fault_request()
        rayon_width["configuration"]["execution"]["rayon_worker_threads"] = 1
        with self.assertRaisesRegex(MODULE.HarnessError, "not the canonical"):
            MODULE.validate_request(rayon_width)
        validator_width = fault_request()
        validator_width["configuration"]["execution"]["validator_worker_threads"] = 1
        with self.assertRaisesRegex(MODULE.HarnessError, "not the canonical"):
            MODULE.validate_request(validator_width)
        cargo_jobs = fault_request()
        cargo_jobs["configuration"]["execution"]["cargo_build_jobs"] = 2
        with self.assertRaisesRegex(MODULE.HarnessError, "not the canonical"):
            MODULE.validate_request(cargo_jobs)
        job = fault_request()
        job["request_id"] = "1" * 64
        with self.assertRaisesRegex(MODULE.HarnessError, "does not bind"):
            MODULE.validate_request(job)

    def test_rust_environment_overrides_ambient_width_and_strips_control_inputs(
        self,
    ) -> None:
        bound = fault_request()
        with mock.patch.dict(
            MODULE.os.environ,
            {
                "RAYON_NUM_THREADS": "1",
                "CARGO_BUILD_JOBS": "99",
                "CARGO_INCREMENTAL": "1",
                "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "99",
                "RUSTFLAGS": "-C target-cpu=native",
                "RUSTC_WRAPPER": "/tmp/substitute-rustc",
                "IROHA_TEST_STALE": "must-not-survive",
                "APS_REAL_PROCESS_STALE": "must-not-survive",
                "APS_UNRELATED": "preserved",
            },
            clear=False,
        ):
            environment = MODULE.rust_harness_environment(bound)
        self.assertEqual(
            environment["RAYON_NUM_THREADS"],
            str(MODULE.runner.RAYON_WORKER_THREADS),
        )
        self.assertEqual(
            environment["CARGO_BUILD_JOBS"],
            str(MODULE.runner.CARGO_BUILD_JOBS),
        )
        self.assertEqual(environment["CARGO_INCREMENTAL"], "0")
        self.assertEqual(
            environment["CARGO_PROFILE_RELEASE_CODEGEN_UNITS"],
            str(MODULE.runner.CARGO_RELEASE_CODEGEN_UNITS),
        )
        self.assertNotIn("RUSTFLAGS", environment)
        self.assertNotIn("RUSTC_WRAPPER", environment)
        self.assertNotIn("IROHA_TEST_STALE", environment)
        self.assertNotIn("APS_REAL_PROCESS_STALE", environment)
        self.assertEqual(environment["APS_UNRELATED"], "preserved")

    def test_rust_result_cannot_be_reused_across_request_or_nonce(self) -> None:
        for factory in (fault_request, leakage_request):
            bound = factory(); request_sha = '3'*64
            for key in ('request_id', 'request_sha256', 'invocation_nonce', 'commit'):
                stale = rust_result(bound, request_sha)
                stale[key] = '1'*(40 if key == 'commit' else 64)
                with self.assertRaisesRegex(MODULE.HarnessError, 'exact invocation'):
                    MODULE.validate_rust_result(stale, request=bound, request_sha=request_sha)

    def test_transparent_control_accepts_zero_proof_bytes_but_private_does_not(self) -> None:
        for profile in MODULE.runner.PROFILES:
            result, request, ready, vector = native_fixture(profile)
            semantics.native_payload(result, request, ready, vector)
            result['payload']['proof_bytes'] = 1 if profile == 'transparent_control' else 0
            with self.assertRaisesRegex(semantics.control.SessionProtocolError, 'proof/receipt sizes'):
                semantics.native_payload(result, request, ready, vector)

    def test_rust_result_requires_validator_scaled_da_and_complete_inventory(self) -> None:
        bound = fault_request(8)
        request_sha = "3" * 64
        too_few = rust_result(bound, request_sha)
        too_few["signed_rs16_da_observations"] = 1
        with self.assertRaisesRegex(MODULE.HarnessError, "per-validator"):
            MODULE.validate_rust_result(too_few, request=bound, request_sha=request_sha)
        missing = rust_result(bound, request_sha)
        missing["process_inventory"].pop()
        with self.assertRaisesRegex(MODULE.HarnessError, "topology mismatch"):
            MODULE.validate_rust_result(missing, request=bound, request_sha=request_sha)

    def test_atomic_publication_never_replaces_existing_response(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            response_path = Path(temporary) / "response.json"
            MODULE.publish_response(response_path, {"passed": True})
            original = response_path.read_bytes()
            with self.assertRaisesRegex(MODULE.HarnessError, "appeared"):
                MODULE.publish_response(response_path, {"passed": False})
            self.assertEqual(response_path.read_bytes(), original)

    def test_canonical_paths_pin_a_symlinked_ancestor_before_use(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            real = root / "real"
            real.mkdir()
            (real / "request.json").write_text("{}", encoding="utf-8")
            (real / "evidence").mkdir()
            alias = root / "alias"
            alias.symlink_to(real, target_is_directory=True)
            request_path, response_path, evidence_path = MODULE.canonicalize_paths(
                alias / "request.json",
                alias / "response.json",
                alias / "evidence",
            )
            canonical_real = real.resolve()
            self.assertEqual(request_path, canonical_real / "request.json")
            self.assertEqual(response_path, canonical_real / "response.json")
            self.assertEqual(evidence_path, canonical_real / "evidence")

    def test_canonical_paths_reject_a_symlinked_final_component(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            request = root / "request.json"
            request.write_text("{}", encoding="utf-8")
            request_alias = root / "request-alias.json"
            request_alias.symlink_to(request)
            evidence = root / "evidence"
            evidence.mkdir()
            with self.assertRaisesRegex(MODULE.HarnessError, "symbolic links"):
                MODULE.canonicalize_paths(
                    request_alias,
                    root / "response.json",
                    evidence,
                )

    def test_static_rust_path_uses_real_processes_controller_and_signed_da(self) -> None:
        python_harness = SCRIPT.read_text(encoding="utf-8")
        localnet = (
            SOURCE_ROOT
            / "integration_tests/tests/nexus/atomic_private_settlement_localnet.rs"
        ).read_text(encoding="utf-8")
        harness = (
            SOURCE_ROOT
            / "integration_tests/tests/nexus/atomic_private_settlement_real_process_harness.rs"
        ).read_text(encoding="utf-8")
        transport = (
            SOURCE_ROOT
            / "integration_tests/tests/nexus/atomic_private_settlement_transport.rs"
        ).read_text(encoding="utf-8")
        private_benchmark = harness[
            harness.index("fn run_real_process_private_benchmark") : harness.index(
                "fn write_real_process_result"
            )
        ]
        self.assertIn("atomic_private_settlement_real_process_benchmark_session_harness", harness)
        self.assertNotIn("BENCHMARK_TEST_NAME", python_harness)
        self.assertIn("atomic_private_settlement_real_process_leakage_harness", harness)
        self.assertIn("run_real_process_leakage_campaign", harness)
        self.assertIn("ensure_leakage_sources_redacted", harness)
        self.assertIn("let mut output_rng = rand::rngs::SysRng;", harness)
        self.assertIn("let mut capsule_rng = rand::rngs::SysRng;", harness)
        self.assertNotIn("rand_core_06", harness)
        self.assertIn("prepare_leg_with_private_data_and_rngs", harness)
        self.assertIn('TCPDUMP = Path("/usr/sbin/tcpdump")', python_harness)
        self.assertIn("process.send_signal(signal.SIGINT)", python_harness)
        self.assertIn("capture_split.derive_split_packet_counts", python_harness)
        self.assertIn("def rust_harness_environment(", python_harness)
        self.assertIn('"RAYON_NUM_THREADS": str(', python_harness)
        self.assertIn('"CARGO_BUILD_JOBS": str(', python_harness)
        self.assertIn('"CARGO_INCREMENTAL": "1" if', python_harness)
        self.assertIn('name.startswith("CARGO_PROFILE_")', python_harness)
        self.assertIn("REAL_PROCESS_VALIDATOR_WORKER_THREADS", localnet)
        self.assertIn('["concurrency", "rayon_global_threads"]', localnet)
        self.assertIn("REAL_PROCESS_RAYON_WORKER_THREADS", harness)
        self.assertIn("exact {len(runner.SURFACE_FILES)}-file inventory", python_harness)
        self.assertIn("with_private_settlement_route_control", harness)
        self.assertIn("verify_controller_readiness", harness)
        self.assertIn("private_settlement_route_control()", harness)
        self.assertNotIn("consensus_message_control()", harness)
        self.assertNotIn("native_amx_fault_control()", harness)
        self.assertIn("process_id()", harness)
        self.assertIn("get_sumeragi_finality_proof", harness)
        self.assertIn("authenticated_native_history", harness)
        # Live finality qualifies signed RS16 transport only from the certified original
        # source replayed against the retained process log; restart recovery adds none.
        self.assertIn('#[path = "atomic_private_settlement_transport.rs"]', harness)
        self.assertIn("verify_signed_rs16_transport(", harness)
        self.assertIn("transport_evidence::verify_live(path, &expected,", harness)
        self.assertIn("match verify(&bytes[..end], expected)", transport)
        self.assertIn("error.is::<PendingApplication>()", transport)
        self.assertIn("bytes.starts_with(&prior)", transport)
        self.assertIn(
            "recovered_finality_requires_the_original_anchor_without_new_transport", harness
        )
        self.assertIn(
            "pub fn verify(log: &[u8], expected: &Expected) -> Result<Verified>",
            transport,
        )
        self.assertIn("fn substituted_or_incomplete_transport_never_qualifies", transport)
        self.assertIn("private_settlement_committee_proof_v1", harness)
        self.assertIn("impl Drop for ProcessResourceSampler", harness)
        self.assertIn("impl Drop for TransparentControlAtomicityObserver", harness)
        # Each observation is one commitment over rows of one State view, not joined reads.
        self.assertIn("fn classify_transparent_control_commitment(", harness)
        self.assertIn(".private_settlement_test_network_transparent_balance_commitment_v1(&ids)?", harness)
        self.assertNotIn("classify_transparent_control_values", harness)
        self.assertIn("atomicity_clients.len() == shape.process_count()", harness)
        self.assertIn("atomicity_observer.begin()", harness)
        self.assertIn("atomicity_observer.finish(3)", harness)
        self.assertIn('"benchmark-before"', private_benchmark)
        self.assertIn(
            "observe_idempotent_finalized_retry(&sponsor, &network, &final_manifest, &submit, &receipt)?",
            private_benchmark,
        )
        retry = harness[
            harness.index("fn observe_idempotent_finalized_retry(") : harness.index(
                "fn finalized_retry_acknowledgment_rejects_wrong_identity_or_height"
            )
        ]
        self.assertIn('"before-finalized-retry"', retry)
        self.assertIn('"after-finalized-retry"', retry)
        self.assertIn("ensure_finalized_retry_acknowledgment(", retry)
        self.assertIn("ensure_fault_state_reverted(&before, &after)?", retry)
        self.assertIn(
            "FaultContinuousObserverV1::start", private_benchmark
        )
        self.assertIn(
            "atomicity_observer.finish(&atomicity_after)", private_benchmark
        )
        self.assertNotIn("TODO:", private_benchmark)
        self.assertNotIn("&deltas,\n        &deltas,", private_benchmark)
        self.assertIn("run_real_process_transparent_control_benchmark", harness)
        self.assertIn("SettleAtomic", harness)
        self.assertNotIn("Transfer::asset", harness)
        self.assertIn("monetary_movement_count", harness)
        self.assertNotIn("request.participants - 1", harness)
        self.assertIn("CanExecuteSettlement", localnet)
        self.assertIn("wait_for_identical_settlement_finality", harness)
        self.assertIn("proof_bytes: 0", harness)
        self.assertIn(
            'include!("atomic_private_settlement_real_process_harness.rs")', localnet
        )


    def test_private_sessions_measure_one_product_call_and_its_verified_receipt(self):
        root = SOURCE_ROOT / "integration_tests/tests/nexus"
        harness = (root / "atomic_private_settlement_real_process_harness.rs").read_text()
        primary = harness[harness.index("fn run_real_process_private_benchmark("):
                          harness.index("struct PrivateBenchmarkExecution")]
        self.assertNotIn("shape.participants == PARTICIPANT_COUNT", primary)
        self.assertLess(primary.index("benchmark_one_call::Case::new"), primary.index('measurement_boundary("ready")'))
        self.assertLess(primary.index('measurement_boundary("ready")'), primary.index("payment.measure("))
        self.assertLess(primary.index("payment.measure("), primary.index('measurement_boundary("finished")'))
        owner = (root / "atomic_private_settlement_benchmark_one_call.rs").read_text()
        self.assertIn("OneCallPrivateSettlementOperation::new(", owner)
        self.assertEqual(owner.count("runtime.block_on(operation.run(&options))"), 1)
        self.assertNotIn("operation.prepare(", owner)
        self.assertNotIn("operation.recover(", owner)
        self.assertIn("VerifiedPrivateSettlementOutcome::Settled(receipt)", owner)
        self.assertLess(owner.index("runtime.block_on(operation.run(&options))"), owner.index("Ok((receipt, Instant::now()))"))
        self.assertNotIn("wait_for_identical_receipt", owner)
        self.assertLess(primary.index('measurement_boundary("finished")'), primary.index("wait_for_identical_receipt"))
        self.assertIn("all_peers_receipt == receipt", primary)
        self.assertIn("private_settlement_auditor_capsule_quorum_for_authority_v1(", owner)
        self.assertIn("submit_private_settlement_audit_approval_quorum_for_authority_v1(", owner)
        self.assertIn("private_settlement_committee_proof_v1(", owner)
        self.assertIn("private_settlement_sidecar_material_digest_v1(", owner)
        self.assertIn('assert_no_partial_visibility(network, bundle, "commit-certified")', owner)

    def test_retired_profile_warmups_are_not_a_compatibility_path(self):
        bound = fault_request()
        benchmark = bound['configuration']['benchmark']
        benchmark['warmups_per_profile'] = benchmark.pop('warmups_per_session')
        with self.assertRaisesRegex(MODULE.HarnessError, 'embedded configuration is invalid'):
            MODULE.validate_request(bound)

    def test_one_shot_benchmark_rejects_before_any_execution_owner(self):
        for bound in ({'kind': 'benchmark'}, {**fault_request(), 'kind': 'benchmark'}):
            with mock.patch.object(MODULE, 'bind_source_revision') as source, mock.patch.object(MODULE, '_run') as execute:
                with self.assertRaisesRegex(MODULE.HarnessError, 'retained session owner'):
                    MODULE.validate_request(bound)
                with self.assertRaisesRegex(MODULE.HarnessError, 'fault and leakage only'):
                    MODULE.run_rust_harness(Path('unused'), b'{}', bound, Path('unused'))
                source.assert_not_called(); execute.assert_not_called()


class RustHarnessWireContractTests(unittest.TestCase):
    """Bind the Python request builders and result readers to the Rust harness structs.

    The Rust harness decodes every release request with unknown fields denied, so
    a Python key the struct does not declare stops the run before any network
    starts. Field names are read from the Rust source rather than pinned here.
    """

    @classmethod
    def setUpClass(cls) -> None:
        cls.rust = RUST_HARNESS.read_text(encoding="utf-8")

    def assert_rust_shape(
        self,
        value: Any,
        struct: str,
        nested: dict[str, tuple[str, dict[str, Any]]],
        label: str,
    ) -> None:
        fields, denies_unknown = rust_struct(self.rust, struct)
        self.assertTrue(denies_unknown, f"{struct} must deny unknown JSON fields")
        self.assertIsInstance(value, dict, label)
        self.assertEqual(set(value), set(fields), f"{label} differs from Rust {struct}")
        for key, (child, grandchildren) in nested.items():
            items = value[key] if isinstance(value[key], list) else [value[key]]
            self.assertTrue(items, f"{label}.{key} is empty")
            for index, item in enumerate(items):
                self.assert_rust_shape(item, child, grandchildren, f"{label}.{key}[{index}]")

    def built_requests(self) -> dict[str, dict[str, Any]]:
        """Build one request of each kind with the release runner's own builder."""

        runner = MODULE.runner
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            configuration_path = root / "configurations" / "n3.json"
            configuration_path.parent.mkdir()
            runner.write_json(
                configuration_path,
                runner.build_configuration(
                    3,
                    seeds=tuple(range(runner.MIN_FAULT_SEEDS)),
                    warmups=runner.MIN_WARMUPS,
                    measured=runner.MIN_MEASURED,
                ),
            )
            configuration = runner.file_binding(configuration_path)
            manifest_path = root / "configuration-manifest-v1.json"
            runner.write_json(
                manifest_path,
                {
                    "configurations": [
                        {"participants": 3, "path": "configurations/n3.json", **configuration}
                    ]
                },
            )
            canaries = runner.build_canary_manifest(COMMIT)
            canary_path = root / "canary-manifest-v1.json"
            runner.write_json(canary_path, canaries)
            frozen_plan = {
                "commit": COMMIT,
                "hardware": {"sha256": HARDWARE, "profile_sha256": HARDWARE_PROFILE},
                "configuration_manifest": {
                    "path": manifest_path.name,
                    **runner.file_binding(manifest_path),
                },
                "canary_manifest": {
                    "path": canary_path.name,
                    **runner.file_binding(canary_path),
                },
            }
            common = {
                "invocation_nonce": NONCE,
                "participants": 3,
                "seed": 0,
                "configuration_sha256": configuration["sha256"],
            }
            selected = runner.canaries_for_variant(canaries, "left")
            jobs = {
                "fault": {**common, "request_id": "1" * 64, "kind": "fault", "run": 0},
                "leakage": {
                    **common,
                    "request_id": "2" * 64,
                    "kind": "leakage",
                    "run": 0,
                    "variant": "left",
                    "canary_names": [entry["name"] for entry in selected],
                    "canary_commitments": {
                        entry["name"]: runner.object_digest(entry) for entry in selected
                    },
                },
                "benchmark": {
                    **common,
                    "request_id": "3" * 64,
                    "kind": "benchmark",
                    "profile": "private",
                    "warmup": True,
                    "session_id": "4" * 64,
                    "session_invocation_nonce": "5" * 64,
                    "session_attempt_index": 0,
                    "workload_manifest_sha256": runner.object_digest(
                        accounting.build_benchmark_workload_policy(3)
                    ),
                },
            }
            return {
                kind: runner.build_request(frozen_plan, root, job)
                for kind, job in jobs.items()
            }

    def test_runner_requests_have_exactly_the_rust_request_fields(self) -> None:
        requests = self.built_requests()
        self.assert_rust_shape(
            requests["fault"],
            "RealProcessFaultRequestV1",
            {
                "payload": (
                    "RealProcessFaultPayloadV1",
                    {
                        "prepare_qc_normalization": (
                            "RealProcessPrepareQcNormalizationRequestV1",
                            {},
                        )
                    },
                )
            },
            "fault request",
        )
        self.assert_rust_shape(
            requests["leakage"],
            "RealProcessLeakageRequestV1",
            {
                "payload": (
                    "RealProcessLeakagePayloadV1",
                    {
                        "canaries": ("RealProcessLeakageCanaryV1", {}),
                        "capture_surfaces": ("RealProcessLeakageCaptureSurfaceV1", {}),
                    },
                )
            },
            "leakage request",
        )
        self.assert_rust_shape(
            requests["benchmark"],
            "RealProcessBenchmarkRequestV1",
            {"payload": ("RealProcessBenchmarkPayloadV1", {})},
            "benchmark request",
        )
        # The driver admits exactly what the runner emits for fault and leakage.
        self.assertEqual(MODULE.REQUEST_FIELDS, set(requests["fault"]))
        self.assertEqual(MODULE.REQUEST_FIELDS, set(requests["leakage"]))
        self.assertEqual(MODULE.FAULT_REQUEST_PAYLOAD_FIELDS, set(requests["fault"]["payload"]))
        self.assertEqual(
            MODULE.LEAKAGE_REQUEST_PAYLOAD_FIELDS, set(requests["leakage"]["payload"])
        )

    def test_embedded_configuration_carries_every_key_the_rust_check_reads(self) -> None:
        reads = rust_configuration_reads(self.rust)
        self.assertIn("consensus", {outer for outer, _ in reads})
        configuration = self.built_requests()["fault"]["configuration"]
        for outer, inner in sorted(reads):
            self.assertIn(inner, configuration.get(outer, {}), f"configuration.{outer}.{inner}")
            if outer == "consensus":
                # Every consensus flag the Rust check reads must be a literal true.
                self.assertIs(configuration[outer][inner], True, f"configuration.{outer}.{inner}")

    def test_result_readers_admit_exactly_the_rust_result_fields(self) -> None:
        for struct in ("RealProcessFaultResultV1", "RealProcessLeakageResultV1"):
            self.assertEqual(MODULE.RUST_RESULT_FIELDS, set(rust_struct(self.rust, struct)[0]), struct)
        for struct, python_fields in (
            ("RealProcessLeakageResultPayloadV1", MODULE.LEAKAGE_RUST_RESULT_FIELDS),
            ("RealProcessLeakageArtifactV1", MODULE.runner.LEAKAGE_ARTIFACT_FIELDS),
            ("RealProcessBenchmarkTerminalV1", accounting.RUST_TERMINAL_FIELDS),
            ("RealProcessBenchmarkResultV1", accounting.SUCCESS_RESULT_FIELDS),
            ("RealProcessBenchmarkResultPayloadV1", semantics.NATIVE_PAYLOAD_FIELDS),
        ):
            self.assertEqual(set(python_fields), set(rust_struct(self.rust, struct)[0]), struct)

    def test_request_version_must_be_the_json_integer_one(self) -> None:
        # Norito decodes `version` as an integer, so JSON `true` or `1.0` is not version 1.
        self.assertEqual(MODULE.validate_request(fault_request())["version"], 1)
        for wrong in (True, 1.0):
            with self.subTest(version=wrong):
                request = fault_request()
                request["version"] = wrong
                with self.assertRaisesRegex(MODULE.HarnessError, "protocol header"):
                    MODULE.validate_request(request)

    def test_fault_payload_scalars_keep_their_json_types(self) -> None:
        # Norito decodes these as a boolean and an integer: `1` is not `true`, `true` is not `1`.
        for field, wrong in (
            ("restart_coordinator", 1),
            ("maximum_simultaneously_unavailable_per_committee", True),
        ):
            with self.subTest(field=field):
                request = fault_request()
                request["payload"][field] = wrong
                with self.assertRaisesRegex(MODULE.HarnessError, "canonical release matrix"):
                    MODULE.validate_request(request)

    def test_embedded_configuration_scalars_keep_their_json_types(self) -> None:
        # The Rust check reads `cargo_build_jobs` as an unsigned integer; a JSON
        # `true` must fail here even when the digest and job binding are recomputed.
        request = fault_request()
        request["configuration"]["execution"]["cargo_build_jobs"] = True
        configuration_bytes = (
            json.dumps(request["configuration"], ensure_ascii=False, indent=2, sort_keys=True)
            + "\n"
        ).encode()
        request["configuration_sha256"] = hashlib.sha256(configuration_bytes).hexdigest()
        request["request_id"] = MODULE.runner.object_digest(
            {
                "kind": "fault",
                "participants": request["participants"],
                "seed": request["seed"],
                "run": request["run"],
                "configuration_sha256": request["configuration_sha256"],
            }
        )
        with self.assertRaisesRegex(MODULE.HarnessError, "not the canonical release profile"):
            MODULE.validate_request(request)

    def test_unencodable_strings_are_refused_not_raised(self) -> None:
        # Strict JSON decodes an escaped unpaired surrogate, which has no UTF-8
        # encoding; the typed comparison must report the ordinary refusal.
        for label, place, message in (
            ("fault payload", lambda r: r["payload"]["phase_cuts"], "canonical release matrix"),
            ("configuration", lambda r: r["configuration"]["participant_visibilities"],
             "not the canonical release profile"),
        ):
            with self.subTest(label=label):
                request = fault_request()
                place(request)[0] = "\ud800"
                text = json.dumps(request)
                self.assertIn("\\ud800", text)
                decoded = MODULE._strict_json_loads(text, "harness request")
                with self.assertRaisesRegex(MODULE.HarnessError, message):
                    MODULE.validate_request(decoded)

    def test_outer_topology_integers_keep_their_json_types(self) -> None:
        # Norito decodes these outer fields as integers, so `4.0` is not `4`.
        for field in (
            "validators_per_dataspace",
            "global_validators",
            "minimum_signed_rs16_da_observations",
        ):
            with self.subTest(field=field):
                request = fault_request()
                request[field] = float(request[field])
                with self.assertRaisesRegex(MODULE.HarnessError, "mandatory release topology"):
                    MODULE.validate_request(request)


if __name__ == "__main__":
    unittest.main()
