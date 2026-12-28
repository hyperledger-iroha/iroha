"""Negative controls for the Kotodama qualification evidence checks."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from scripts import qualify_kotodama as gate


IMAGE = "c1" * 32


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
                    "host_profile": "iroha.ivm.c10.v1"},
        "totals": {"proved": 6, "refuted": 0, "unknown": 0, "unsupported": 0},
        "entries": [{"kind": kind, "name": name, "source_obligations": 1,
                     "bytecode_obligations": 1, "success": "model", "nontrivial_ensures": 1}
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
                "schedule_hash": "ab" * 32, "native_transfer_gas": 180, "state_value_codec_base": 32,
                "limit": gate.GAS_LIMIT, "outcomes": "normal_return_including_err",
                "entries": [{"name": entry, "status": "checked", "upper_bound": gate.GAS_LIMIT}
                            for entry in ["tick", "hajimari"]],
            },
        ],
    }


def summary(*names):
    listed = "\n".join(f"    {name}" for name in names)
    return (f"\nsuccesses:\n{listed}\n\ntest result: ok. {len(names)} passed; 0 failed; "
            "0 ignored; 0 measured; 5 filtered out; finished in 0.01s\n")


def transcript():
    rows = [f"test {gate.PAID} ... ok", f"KOTODAMA_DRIVER image_hash={IMAGE} gas_limit={gate.GAS_LIMIT}"]
    for height, (method, status) in enumerate(gate.CHARGES, 2):
        rows.append(f"KOTODAMA_SETTLED method={method} tx={height:064x} height={height} "
                    f"status={status} validators=4 fee=1.005 gas=100")
    rows.append(f"KOTODAMA_REPLAYED method=deposit tx={7:064x} height=7 tip=9 principal=10 fee=1.005")
    return "\n".join(rows) + summary(gate.PAID)


class Qualification(unittest.TestCase):
    def test_old_compiler_without_the_private_call_regressions_is_rejected(self):
        for name, missing in (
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
                compiler="503235fbe578ffe811de38931c23472ff4bf86cf11731db61439ab8797a9b8f3",
            )
            with patch.object(gate, "ROOT", root):
                for field in [None, "compiler", "source", "source_hash"]:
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
                            self.assertEqual(gate.prove(compiler, output, {}), IMAGE)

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
            lambda doc: doc["checkers"][-1]["entries"].pop(),
            lambda doc: doc["checkers"][-1]["entries"][0].update(upper_bound=gate.GAS_LIMIT + 1),
        ]:
            candidate = proof()
            change(candidate)
            with self.assertRaises(ValueError):
                gate.driver_proof(candidate)

    def test_progress_alone_cannot_replace_complete_driver_coverage(self):
        for change in [
            lambda doc: doc.update(specified=False),
            lambda doc: doc["subject"].update(host_profile="other"),
            lambda doc: doc["totals"].update(unknown=1),
            lambda doc: doc["units"].pop(),
            lambda doc: doc["entries"].pop(),
            lambda doc: doc["entries"][0].update(success="unreachable"),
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
        lines = "test first ... WARN peer startup\nok\ntest second ... ok\nsuccesses:\n"
        closing = summary("first", "second")
        exits = "SUMERAGI_CLEAN_EXITS 4\n" * 2 + "SUMERAGI_CLEAN_EXITS 9\n"
        gate.validate("sumeragi", {"first", "second"}, lines + exits + closing)
        for invalid in [lines + exits, lines + closing, lines + exits * 2 + closing,
                        lines + exits + closing.replace("0 ignored", "1 ignored"),
                        lines + exits + closing.replace("2 passed", "1 passed"),
                        lines + exits + summary("first", "first"),
                        lines + exits + "skipping network startup" + closing]:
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
