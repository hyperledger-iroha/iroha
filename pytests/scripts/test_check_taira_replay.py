"""Offline report comparison tests. All seats and decisions here are synthetic."""

import copy
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import check_taira_replay as replay


class ReplayTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.paths = [self.root / f"seat-{i}.json" for i in range(4)]
        self.pins = {
            "source_revision": "0a" * 20,
            "build_fingerprint": "25ec97a1fccca8c55d15ae791fba23029702819ab383a2ba731f8022b61dab6f",
            "last_archived": 23000,
            "archived_block_hash": "0d" * 32,
            "tip_height": 23006,
            "tip_hash": "0f" * 32,
            "tip_result": "12" * 32,
            "selection_id": "14" * 32,
            "active_execution_policy_hash": "16" * 32,
            "validators": [],
        }
        self.reports = []
        for i in range(4):
            identity = {
                "node_id": "ea0130" + f"A{i}" * 48,
                "node_fingerprint": f"b{2 * i + 1}" * 32,
                "node_config_fingerprint": "c3" * 32,
            }
            self.pins["validators"].append(identity)
            self.reports.append({
                "tip_height": 23006, "replayed_to": 23006,
                "start": {"height": 23001 + i, "source": "snapshot"},
                "outcome": "matched", "divergence": None, "missing_height": None,
                "taira_replay_compatibility": {
                    "status": "matched_replay",
                    "node_identity": {
                        **identity, "initial_committee_size": 4,
                        "network_id": replay.NETWORK_ID, "genesis_hash": replay.GENESIS_HASH,
                    },
                    "diagnostic_build": {
                        "version": "3.0.0", "source_revision": "0a" * 20,
                        "build_fingerprint": "25ec97a1fccca8c55d15ae791fba23029702819ab383a2ba731f8022b61dab6f",
                    },
                    "consensus_fingerprint": "91" * 32, "config_fingerprint": replay.ORIGIN_CONFIG,
                    "protocol_version": 1, "wire_schema_hash": "93" * 32,
                    "nexus_policy_digest": "94" * 32,
                    "host_profiles": ["95" * 32, "96" * 32],
                    "required_host_profiles": ["96" * 32],
                    "execution_policy_hash": "97" * 32, "nexus_amx_context_hash": "98" * 32,
                    "active_execution_policy_hash": "16" * 32, "selection_id": "14" * 32,
                    "foundation_height": 5527,
                    "foundation_block_hash": "9a8febac85ddc17b5d13dac92ffacec7e40544839b461a551d095aeade7e6229",
                    "last_archived": 23000, "archived_block_hash": "0d" * 32,
                    "tip_height": 23006, "tip_hash": "0f" * 32, "tip_result": "12" * 32,
                },
                "kagemusha_suffix_rows": {
                    "schema": "kagemusha.suffix-row-inventory.v1", "height": 23006,
                    "total_ledger_rows": 12, "begin_rows": 1, "stage_rows": 2,
                    "final_rows": 0, "rows_digest": "df" * 32,
                },
                "sorafs_authority_inventory": {
                    "height": 23006, "selection_id": "14" * 32,
                    "inventory_clear": True, "failure_reason": None,
                },
            })
            self.write(i, self.reports[i])

    def write(self, i, report):
        raw = (json.dumps(report) + "\n").encode()
        self.paths[i].write_bytes(raw)
        self.pins["validators"][i]["report_sha256"] = hashlib.sha256(raw).hexdigest()

    def run_cli(self):
        pins = self.root / "pins.json"
        pins.write_text(json.dumps(self.pins))
        return subprocess.run(
            [sys.executable, "-B", replay.__file__, "--pins", pins, *reversed(self.paths)],
            capture_output=True, text=True, check=False,
        )

    def test_cli_checks_all_four_independent_files_in_any_order(self):
        self.reports[0]["sorafs_authority_inventory"] = None
        self.write(0, self.reports[0])
        run = self.run_cli()
        self.assertEqual(run.returncode, 0, run.stderr)
        result = json.loads(run.stdout)
        self.assertEqual(result["status"], "offline_reports_agree")
        self.assertEqual(result["validators"], 4)
        self.assertEqual(result["snapshot_heights"], [23001, 23002, 23003, 23004])
        self.assertFalse(result["migration_verified"])
        self.assertFalse(result["live_authority"])
        self.assertNotIn("node_id", run.stdout)
        self.paths[0].write_bytes(self.paths[0].read_bytes() + b" ")
        refusal = self.run_cli()
        self.assertEqual(refusal.returncode, 1)
        self.assertIn("digest", refusal.stderr)
        self.assertFalse(refusal.stdout)

    def test_optional_sorafs_observations_must_agree_when_present(self):
        for i, report in enumerate(self.reports):
            report["sorafs_authority_inventory"].update(
                inventory_clear=False, failure_reason="unresolved obligation"
            )
            self.write(i, report)
            if i == 0:
                with self.assertRaisesRegex(ValueError, "SoraFS observations"):
                    replay.compare(self.pins, self.paths)
        result = replay.compare(self.pins, self.paths)
        self.assertFalse(result["live_authority"])

    def test_rejects_missing_and_duplicate_seats(self):
        for paths in (self.paths[:-1], self.paths[:3] + self.paths[1:2], self.paths * 2):
            with self.subTest(paths=paths), self.assertRaises(ValueError):
                replay.compare(self.pins, paths)
        for key in ("node_id", "node_fingerprint", "report_sha256"):
            pins = copy.deepcopy(self.pins)
            pins["validators"][3][key] = pins["validators"][1][key]
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "duplicate"):
                replay.compare(pins, self.paths)

    def test_rejects_untrusted_cut_and_identity(self):
        for field, value in (
            ("tip_result", "33" * 32), ("tip_hash", "1" * 64), ("tip_height", 23005),
            ("archived_block_hash", "ff" * 32), ("last_archived", 5527),
            ("selection_id", "1" * 64), ("active_execution_policy_hash", "ab" * 32),
            ("source_revision", "local-fast-build"), ("build_fingerprint", "77" * 32),
            ("validators", self.pins["validators"][:3]),
        ):
            with self.subTest(field=field), self.assertRaises(ValueError):
                replay.compare({**self.pins, field: value}, self.paths)
        pins = copy.deepcopy(self.pins)
        pins["validators"][0]["report_sha256"], pins["validators"][1]["report_sha256"] = (
            pins["validators"][1]["report_sha256"], pins["validators"][0]["report_sha256"]
        )
        with self.assertRaisesRegex(ValueError, "validator"):
            replay.compare(pins, self.paths)

    def test_refuses_invalid_reports_even_when_files_match_collection_digests(self):
        compat = "taira_replay_compatibility"
        mutations = {
            "": [("outcome", "missing_history"), ("missing_height", 23004), ("divergence", {}),
                 ("replayed_to", 23005), ("tip_height", 23007), (compat, None), ("unknown", 0)],
            "start": [("source", "genesis"), ("height", 0), ("height", 23000),
                      ("height", 23006), ("height", 23001.0)],
            compat: [("status", "pending"), ("foundation_block_hash", "77" * 32),
                     ("foundation_height", 5531), ("last_archived", 22999),
                     ("protocol_version", True), ("tip_result", "33" * 32),
                     ("host_profiles", ["96" * 32] * 2), ("required_host_profiles", ["77" * 32]),
                     ("host_profiles", ["97" * 32, "96" * 32]),
                     *[(key, "77" * 32) for key in sorted(replay.HANDSHAKE)]],
            compat + ".node_identity": [("node_id", "fake"), ("network_id", "wrong"),
                                       ("genesis_hash", "77" * 32), ("initial_committee_size", 7),
                                       ("node_config_fingerprint", "51" * 32)],
            compat + ".diagnostic_build": [("version", "different"), ("source_revision", "aa" * 20)],
            "kagemusha_suffix_rows": [("rows_digest", "37" * 32), ("height", 23001),
                                      ("begin_rows", True), ("final_rows", 25)],
            "sorafs_authority_inventory": [("height", 23000), ("inventory_clear", 1)],
        }
        for path, changes in mutations.items():
            for key, value in changes:
                report = copy.deepcopy(self.reports[1])
                target = report
                for segment in path.split(".") if path else []:
                    target = target[segment]
                target[key] = value
                self.write(1, report)
                with self.subTest(path=path, field=key, value=value), self.assertRaises(ValueError):
                    replay.compare(self.pins, self.paths)

    def test_matching_reports_cannot_replace_origin_or_misstate_binary_version(self):
        for reason in ("configuration", "build fingerprint"):
            for i, original in enumerate(self.reports):
                report = copy.deepcopy(original)
                compat = report["taira_replay_compatibility"]
                if reason == "configuration":
                    compat["config_fingerprint"] = "ab" * 32
                else:
                    compat["diagnostic_build"]["version"] = "3.1.0"
                self.write(i, report)
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                replay.compare(self.pins, self.paths)

    def test_refuses_ambiguous_or_unbounded_input(self):
        path = self.paths[0]
        for raw in (b'{"a":1,"a":1}', b"{}{}", b"\xff", b"x" * (replay.MAX_INPUT + 1)):
            path.write_bytes(raw)
            with self.subTest(size=len(raw)), self.assertRaises(ValueError):
                replay.read_input(path)
        path.unlink()
        path.symlink_to(self.paths[1])
        with self.assertRaises(OSError):
            replay.read_input(path)

    def test_report_field_names_track_native_daemon(self):
        report = self.reports[0]
        compat = report["taira_replay_compatibility"]
        for path, name, obj in (
            ("replay_check.rs", "ReplayCheckReportV1", report),
            ("replay_check.rs", "ReplayStartV1", report["start"]),
            ("replay_check.rs", "ReplaySorafsAuthorityInventoryV1", report["sorafs_authority_inventory"]),
            ("replay_check/suffix_inventory.rs", "KagemushaSuffixRowInventoryV1", report["kagemusha_suffix_rows"]),
            ("replay_check/taira_compatibility.rs", "TairaReplayCompatibilityV1", compat),
            ("compatibility_probe.rs", "NodeConfigIdentityV1", compat["node_identity"]),
            ("compatibility_probe.rs", "DiagnosticBuildIdentityV1", compat["diagnostic_build"]),
        ):
            with self.subTest(name=name):
                code = (ROOT / "crates/irohad/src" / path).read_text()
                body = code.split("pub struct " + name + " {", 1)[1].split("\n}", 1)[0]
                self.assertEqual(set(re.findall(r"^    pub (\w+):", body, re.M)), set(obj))
