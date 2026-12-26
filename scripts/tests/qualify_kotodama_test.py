"""Negative controls for the Kotodama qualification evidence checks."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from scripts import qualify_kotodama as gate


IMAGE = "c1" * 32


def proof():
    return {
        "subject": {"name": "Drain", "image_hash": IMAGE, "require_coverage": True},
        "proved": True,
        "checkers": [
            {"name": "lean", "status": "checked"},
            {"name": "kotodama-kernel", "status": "checked"},
            {"name": "ivm-bytecode", "status": "checked", "functions": {"total": 2, "validated": 2}},
            {
                "name": "ivm-return-gas", "scope": "prepared_root_return", "status": "checked",
                "schedule_hash": "ab" * 32, "native_transfer_gas": 180, "state_value_codec_base": 32,
                "limit": gate.GAS_LIMIT, "outcomes": "normal_return_including_err",
                "entries": [{"name": entry, "status": "checked", "upper_bound": gate.GAS_LIMIT}
                            for entry in ["tick", "hajimari"]],
            },
        ],
    }


def transcript():
    rows = [f"test {gate.PAID} ... ok", f"KOTODAMA_DRIVER image_hash={IMAGE} gas_limit={gate.GAS_LIMIT}"]
    for height, (method, status) in enumerate(gate.CHARGES, 2):
        rows.append(f"KOTODAMA_SETTLED method={method} tx={height:064x} height={height} "
                    f"status={status} validators=4 fee=1.005 gas=100")
    rows.append(f"KOTODAMA_REPLAYED method=deposit tx={7:064x} height=7 tip=9 principal=10 fee=1.005")
    return "\n".join(rows)


class Qualification(unittest.TestCase):
    def test_scoped_proof_needs_all_checkers_and_both_entries(self):
        self.assertEqual(gate.driver_proof(proof()), IMAGE)
        for change in [
            lambda doc: doc.update(proved=False),
            lambda doc: doc["subject"].update(require_coverage=False),
            lambda doc: doc["checkers"][0].update(status="not_run"),
            lambda doc: doc["checkers"][2]["functions"].update(validated=1),
            lambda doc: doc["checkers"][-1].update(scope="prepared_root_execution"),
            lambda doc: doc["checkers"][-1].update(schedule_hash=""),
            lambda doc: doc["checkers"][-1]["entries"].pop(),
            lambda doc: doc["checkers"][-1]["entries"][0].update(upper_bound=gate.GAS_LIMIT + 1),
        ]:
            candidate = proof()
            change(candidate)
            with self.assertRaises(ValueError):
                gate.driver_proof(candidate)

    def test_admits_only_distinct_ordered_certified_transactions_and_exact_replay(self):
        log = transcript()
        gate.validate("core_api", {gate.PAID}, log, IMAGE)
        for before, after in [
            (IMAGE, "d0" * 32), ("gas_limit=10000000", "gas_limit=999"),
            ("validators=4", "validators=3"), ("status=Rejected", "status=Applied"),
            (f"tx={2:064x}", f"tx={3:064x}"), ("height=2", "height=4"),
            ("method=tick", "method=other"), ("fee=1", "fee=0"), ("gas=100", "gas=101"),
            ("principal=10 fee=1.005", "principal=10 fee=1.006"),
            ("KOTODAMA_REPLAYED", "NO_REPLAY"), ("principal=10", "principal=9"),
            (f"tx={7:064x} height=7 tip", f"tx={4:064x} height=7 tip"), ("tip=9", "tip=8"),
        ]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                gate.validate("core_api", {gate.PAID}, log.replace(before, after), IMAGE)

    def test_missing_or_ignored_processes_do_not_qualify(self):
        lines = "test first ... ok\ntest second ... ok\n"
        exits = "SUMERAGI_CLEAN_EXITS 4\n" * 2 + "SUMERAGI_CLEAN_EXITS 9\n"
        gate.validate("sumeragi", {"first", "second"}, lines + exits)
        for invalid in [lines, lines + exits * 2, lines.replace("ok", "ignored") + exits,
                        lines * 2 + exits, lines + exits + "skipping network startup"]:
            with self.assertRaises(ValueError):
                gate.validate("sumeragi", {"first", "second"}, invalid)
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
