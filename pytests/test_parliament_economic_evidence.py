"""Exercise the public P12 integrity contract using small synthetic file trees."""

import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from scripts import parliament_economic_evidence as evidence


def write(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    data = value if isinstance(value, str) else json.dumps(value)
    path.write_text(data, encoding="utf-8")
    return hashlib.sha256(path.read_bytes()).hexdigest()


class EconomicEvidence(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.repo = Path(directory.name)
        self.report = self.repo / "dist" / "parliament-economics"
        self.checks = self.report / "checks.json"
        sources = {}
        for name in evidence.INPUTS - {evidence.SPEC}:
            sources[name] = write(self.repo / name, name)
        labels = sorted(evidence.LABELS)
        titles = "".join(f"| {label} · Example {label} |\n" for label in labels)
        sources[evidence.SPEC] = write(self.repo / evidence.SPEC, titles)
        fixtures = {}
        for name in evidence.FIXTURES:
            path = "fixtures/governance/" + name
            sources[path] = fixtures[name] = write(self.repo / path, name)
        reports = {}
        for name in ("README.md", "acceptance.md"):
            write(self.report / name, "Synthetic evidence")
        reports["pilot.json"] = write(self.report / "pilot.json", {
            "schema": "parliament_pilot_v1", "source_sha256": sources["scripts/parliament_pilot.py"],
            "fixture_sha256": fixtures["parliament_economics_v1.json"],
        })
        reports["stress.json"] = write(self.report / "stress.json", {
            "schema": "parliament_stress_v1", "archived_G04": {"study_sha256": evidence.STUDY},
            "synthetic": {"source_sha256": sources["scripts/parliament_stress.py"]},
        })
        verdicts = []
        for name, tip in (("admission", 4), ("funded", 21)):
            base = self.report / "network" / name
            hashes = {}
            pins = {"genesis.hash": f"{tip:064x}", f"{tip:04}.context": f"{tip + 1:064x}"}
            for file in evidence.history_files(name, tip):
                hashes[file] = write(base / file, pins.get(file, {} if file == "manifest.json" else name + file))
            index = dict(test=name, tip=tip, approval=False, reviewer=None, validators=4,
                         individual_queue_rejections=12 if tip == 4 else 0, sha256=hashes,
                         genesis_hash=pins["genesis.hash"], last_context=pins[f"{tip:04}.context"])
            reports[f"network/{name}/index.json"] = write(base / "index.json", index)
            verdicts.append(f"{name.title()} verified on 4 validators through height {tip}. "
                            f"Last authenticated publication at {tip-1}. Queue replies are uncertified.")
            reasons = ["wrong external context", "wrong external genesis", "damaged validator proof",
                       "changed publication root", "changed execution root"]
            if tip == 4:
                reasons += ["damaged signed operation", "damaged queue record"]
            verdicts.extend(f"{name} correctly refused {r}" for r in reasons)
        balances = {"a": "3600", **{str(i): "0" for i in range(12)}}
        rows = [dict(height=h, balances=balances, refusal="denied" if h in (10, 13, 20) else None)
                for h in range(2, 22)]
        reports["ledger.json"] = write(self.report / "ledger.json", dict(
            tip=21, last_authenticated_publication=20, rows=rows, genesis_hash=index["genesis_hash"],
            last_context=index["last_context"]))
        cases = {k: dict(owner=evidence.owner(k), remaining="Unreviewed", evidence_kind="Synthetic",
                         shared_fixture=evidence.fixture(k), model_tests=[], core_tests=[k.lower() + "_example"],
                         scenario="Example " + k, policy_version=None, independent_reviewer=None) for k in labels}
        sha = "1" * 64
        controls = {k: dict(criterion=k, failed_with_rule_disabled=["i18_example"],
                            matched_selected_test=True, log_sha256=[sha]) for k in evidence.CONTROLS}
        logs = ("updated-core updated-cli updated-model updated-torii updated-replay updated-shared updated-sdk "
                "ledger-review offline-verdict verified-final lower-joined reference-log lifecycle1-hashes "
                "lifecycle1-hashes-after lifecycle1-tests").split()
        sdk = fixtures["economic_reads_v1.json"]
        self.data = dict(
            run="lifecycle1", log_digests=dict.fromkeys(logs, sha), lifecycle_log_sha256=sha,
            final_binaries=dict.fromkeys(("iroha3d", "parliament_economic_replay",
                                        "sora_parliament_lifecycle_smoke-abcdef"), sha),
            base_commit="a" * 40, network_base_commit="b" * 40, after_network_revision="c" * 40,
            changed_since_named_capture=[], independent_reviewer=None, fixtures=fixtures,
            cases=cases, core=[k.lower() + "_example" for k in labels], model=["another_test"],
            lifecycle=dict.fromkeys(evidence.LIFECYCLE, "passed"), network_inputs=sources,
            other_sdk_sources={"fixtures/governance/economic_reads_v1.json": sdk},
            other_sdk_checks_reported={"fixture_sha256": sdk}, report_digests=reports,
            other_checks=dict(offline_validator_replay=verdicts, ledger_checkpoints=20),
            evidence_sources=sources.copy(), reverse_controls=dict(
                failures=controls, record_sha256=sha, baseline_tests=31, test_sources={}, test_overlay={},
                binaries={"dm": sha, "core": sha}, mutated_sources={
                    "Cargo.toml": {"before": sources["Cargo.toml"], "after": sha}}))
        write(self.checks, self.data)

    def verify(self):
        evidence.verify(self.report, self.repo)

    def test_complete_archive(self):
        self.assertEqual((len(evidence.LABELS), len(evidence.LIFECYCLE), len(evidence.CONTROLS)), (30, 15, 66))
        self.assertEqual([len(evidence.history_files(k, v)) for k, v in evidence.HISTORIES.items()], [46, 150])
        self.verify()

    def test_wrong_owner_missing_witness_and_changed_test_identity(self):
        for path, value in [
            ("cases.I18.owner", "Nobody"), ("cases.G04.core_tests", ["i18_example"]),
            ("core", ["i01_example", "i01_example"]), ("independent_reviewer", "approved"),
            ("lifecycle.unrelated", "passed"), ("changed_since_named_capture", ["Cargo.lock"]),
            ("network_inputs.Cargo.toml", "3" * 64),
            ("reverse_controls.test_sources", {"unmeasured.rs": "0" * 64}),
            ("reverse_controls.test_overlay", {"Cargo.toml": "1" * 64}),
            ("log_digests.lifecycle1-hashes-after", "2" * 64),
            ("reverse_controls.failures.one-group.failed_with_rule_disabled", ["missing"]),
            ("reverse_controls.failures.one-group.failed_with_rule_disabled", []),
            ("reverse_controls.failures.one-group.log_sha256", []),
            ("other_checks.offline_validator_replay", []),
        ]:
            with self.subTest(path=path):
                changed = json.loads(json.dumps(self.data))
                parts = path.split(".")
                if path.startswith("network_inputs."):
                    parts = ["network_inputs", "Cargo.toml"]
                obj = changed
                for part in parts[:-1]:
                    obj = obj[part]
                obj[parts[-1]] = value
                write(self.checks, changed)
                with self.assertRaises(ValueError):
                    self.verify()

    def test_changed_source_fixture_history_and_report(self):
        for path in (self.repo / "Cargo.lock", self.repo / "fixtures/governance/economic_reads_v1.json",
                     self.report / "network/admission/admission-2/refusal-0.nrt",
                     self.report / "network/funded/validator-3/0021.nrt", self.report / "ledger.json"):
            with self.subTest(path=path):
                original = path.read_bytes()
                path.write_bytes(b"altered")
                with self.assertRaisesRegex(ValueError, "digest mismatch"):
                    self.verify()
                path.write_bytes(original)

    def test_substituted_history_entry_even_if_all_hashes_match(self):
        path = self.report / "network/admission/index.json"
        index = json.loads(path.read_bytes())
        files = index["sha256"]
        files["extra"] = files.pop("validator-1/0004.nrt")
        (path.parent / "validator-1/0004.nrt").rename(path.parent / "extra")
        self.data["report_digests"]["network/admission/index.json"] = write(path, index)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "incomplete admission history"):
            self.verify()

    def test_rehashed_duplicate_history(self):
        base = self.report / "network"
        index = json.loads((base / "funded/index.json").read_bytes())
        index["genesis_hash"] = (base / "admission/genesis.hash").read_text()
        index["sha256"]["genesis.hash"] = write(base / "funded/genesis.hash", index["genesis_hash"])
        self.data["report_digests"]["network/funded/index.json"] = write(base / "funded/index.json", index)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "shared genesis"):
            self.verify()

    def test_rehashed_ledger_change_on_refusal(self):
        path = self.report / "ledger.json"
        ledger = json.loads(path.read_bytes())
        ledger["rows"][8]["balances"].update({"a": "3599", "0": "1"})
        self.data["report_digests"]["ledger.json"] = write(path, ledger)
        write(self.checks, self.data)
        with self.assertRaisesRegex(ValueError, "refusal moved funds"):
            self.verify()

    def test_duplicate_key(self):
        self.checks.write_text('{"core":[],"core":[]}', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.verify()

    def test_unsafe_paths_and_symlinks(self):
        for name in ("/absolute", "foo/../Cargo.lock", "./Cargo.lock", "scripts//file", "a\\b"):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "invalid path"):
                evidence.relative(name)
        scripts = self.repo / "scripts"
        scripts.rename(self.repo / "moved")
        scripts.symlink_to("moved", target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "symlink"):
            self.verify()
        (self.report / "unexpected").symlink_to("checks.json")
        with self.assertRaisesRegex(ValueError, "symlink"):
            self.verify()


if __name__ == "__main__":
    unittest.main()
