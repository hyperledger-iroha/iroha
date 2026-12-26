"""Unit checks of the local activation runner. No binaries or networks are started."""

from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import check_parliament_ballot_activation as gate


NETWORK = "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
SUMMARY = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out"


def output(name):
    lines = [f"test {name} ... ", "untrusted-message-must-not-be-retained"]
    if name == gate.PREFIX:
        lines.append("GOVERNED_ACTIVATION_PREFIX validators=4 drafted=test scheduled=false done")
    if name == gate.CANDIDATE:
        lines.append("BALLOT_STAGE stage=signed_genesis testing=true activation=false")
    if name in (gate.PULSE, gate.ACTIVATION):
        stages = gate.STAGES if name == gate.ACTIVATION else gate.STAGES[:3]
        counters = {
            "signed_genesis": " testing=true activation=true",
            "activation_consent": " signatures=4",
            "candidate_scheduled": " height=7",
            "candidate_attested": " validators=4",
            "candidate_activated": " height=20",
            "casting_opened": " findings=6 stamp_bits=28 window_ms=1800000",
            "replayed": " blocks=3 committed_duplicates=0",
        }
        lines.extend(f"BALLOT_STAGE stage={stage}{counters.get(stage, '')}" for stage in stages)
    if name == gate.ACTIVATION:
        lines.extend([
            f"BALLOT_REPLAY_PINS chain=local network={NETWORK} height=2 position=7",
            "GOVERNED_ACTIVATION_COMPLETE validators=4 addition=iroha.governance.parliament.anonymous.v1 "
            + "change_set=" + "ab" * 32 + " height=20",
        ])
    return lines + ["ok", SUMMARY]


class ActivationRunner(unittest.TestCase):
    def test_every_stage_is_required_and_only_stable_fields_are_retained(self):
        lines = output(gate.ACTIVATION)
        row = gate.case_verdict(gate.ACTIVATION, 0, lines)
        self.assertTrue(row["passed"])
        self.assertNotIn("untrusted-message", json.dumps(row))
        for line in lines:
            if line.startswith("BALLOT_") or line.startswith("GOVERNED_"):
                broken = lines.copy()
                broken.remove(line)
                self.assertFalse(gate.case_verdict(gate.ACTIVATION, 0, broken)["passed"])
        for bad in (["skipping"], ["sandboxed"], [" Compiling dependency"], [SUMMARY]):
            self.assertFalse(gate.case_verdict(gate.ACTIVATION, 0, lines + bad)["passed"])
        self.assertFalse(gate.case_verdict(gate.ACTIVATION, 1, lines)["passed"])
        self.assertFalse(gate.case_verdict(gate.PULSE, 0, lines)["passed"])
        self.assertFalse(gate.case_verdict(gate.PREFIX, 0, output(gate.PREFIX)[3:])["passed"])
        self.assertFalse(gate.case_verdict(gate.CANDIDATE, 0, ["running 0 tests"])["passed"])

    def test_signed_genesis_consent_window_and_duplicate_counters_cannot_be_substituted(self):
        for marker, bad in (
            ("activation=true", "activation=false"), ("signatures=4", "signatures=3"),
            ("attested validators=4", "attested validators=3"), ("height=20", "height=7"),
            ("height=20", "height=true"), ("stamp_bits=28", "stamp_bits=1"),
            ("window_ms=1800000", "window_ms=1"), ("committed_duplicates=0", "committed_duplicates=2"),
        ):
            lines = [line.replace(marker, bad) for line in output(gate.ACTIVATION)]
            self.assertFalse(gate.case_verdict(gate.ACTIVATION, 0, lines)["passed"])
        lines = [line.replace("activation=false", "activation=true") for line in output(gate.CANDIDATE)]
        self.assertFalse(gate.case_verdict(gate.CANDIDATE, 0, lines)["passed"])

    def test_wrong_network_is_a_checked_literal_with_the_same_marked_byte(self):
        other = gate.wrong_network(NETWORK)
        self.assertEqual(other, "hash:22C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#7CA2")
        self.assertEqual(gate.wrong_network(other), NETWORK)

    def test_empty_or_duplicated_discovery_fails(self):
        for data in (b"", f"{gate.PULSE}: test\n".encode() * 2):
            result = subprocess.CompletedProcess([], 0, data)
            with patch.object(subprocess, "run", return_value=result), self.assertRaises(ValueError):
                gate.discover(Path("unused"), {}, True)

    def test_inert_run_discovers_new_tests_and_controls_without_retaining_custody(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp).resolve()
            for tool in [*gate.TOOLS.values(), *gate.EXAMPLES, "core_api"]:
                (home / tool).write_bytes(b"test-only")
                (home / tool).chmod(0o700)
            output_dir = home / "evidence"
            archive = output_dir / "public-replay"
            proofs = archive / "proofs"
            ignored = {gate.PULSE, gate.CANDIDATE, gate.ACTIVATION}
            tests = ignored | {gate.PREFIX, gate.GROUP + "new_test"}
            seen, runtimes = set(), []
            receipt = json.dumps({
                "chain": "local", "network_id": NETWORK, "seal": {"height": 2, "position": 7},
                "blocks": 3, "accepted": 2, "rejected_duplicate": 0, "rejected_outside_window": 0,
                "ballots_verified": 2, "other_scope_ballots": 0, "result_root": "ab" * 64,
                "closure": {"opening_anchor": {"height": 3}, "casting_clock_height": 4,
                            "casting_clock_timestamp_ms": 10, "casting_window_ms": 1800000,
                            "closing_ms": 1800010, "closure_anchor": {"height": 5, "timestamp_ms": 1800011},
                            "seats": 3, "accepted_ballots": 2, "aye": 1, "nay": 1, "abstain": 0},
            }).encode()

            def inert(args, *, env, **kwargs):
                self.assertEqual(env["CARGO_BUILD_JOBS"], "1")
                self.assertEqual(env["IROHA_TEST_SKIP_BUILD"], "1")
                self.assertNotIn("PRIVATE_TEST_VALUE", env)
                if "--list" in args:
                    names = ignored if "--ignored" in args else tests
                    data = "".join(f"{name}: test\n" for name in names).encode()
                    return subprocess.CompletedProcess(args, 0, data)
                if "--offline" in args:
                    chain, network, source = args[3:6]
                    self.assertEqual(args[6], "--governed")
                    change, daemon = args[7:9]
                    source = Path(source)
                    failure = None
                    if chain != "local":
                        failure = b"proof breaks authenticated instance"
                    elif network != NETWORK:
                        failure = b"genesis differs from the configured network"
                    elif change != "ab" * 32:
                        failure = b"wrong candidate change set"
                    elif daemon != gate.fingerprint(home / "iroha3d"):
                        failure = b"wrong candidate daemon"
                    elif args[-1] != "7":
                        failure = b"ballot receipt disagrees with its board or anchor"
                    else:
                        for height in range(1, 6):
                            path = source / f"height-{height:05}.nrt"
                            if not path.exists():
                                failure = f"block {height} is not available".encode()
                                break
                            if path.read_bytes() != bytes([height]):
                                failure = f"reading certified height {height}: damaged".encode()
                                break
                    return subprocess.CompletedProcess(args, int(bool(failure)), b"" if failure else receipt, failure)
                name = args[1]
                self.assertIn("--exact", args)
                self.assertEqual("--ignored" in args, name in ignored)
                self.assertFalse(any(path.exists() for path in runtimes))
                runtime = Path(env["TEST_NETWORK_TMP_DIR"])
                runtimes.append(runtime)
                self.assertTrue(runtime.is_dir())
                self.assertNotIn(name, seen)
                seen.add(name)
                if name == gate.ACTIVATION:
                    self.assertEqual(seen, tests)
                    proofs.mkdir()
                    (archive / "verified.json").write_bytes(receipt)
                    for height in range(1, 6):
                        (proofs / f"height-{height:05}.nrt").write_bytes(bytes([height]))
                return subprocess.CompletedProcess(args, 0, "\n".join(output(name)))

            argv = ["runner", "--core-api", str(home / "core_api"), "--examples", str(home),
                    "--bin-dir", str(home), "--out", str(output_dir)]
            with patch.dict(os.environ, {"HOME": str(home), "PRIVATE_TEST_VALUE": "untrusted-message"}, clear=True), \
                    patch.object(sys, "argv", argv), patch.object(subprocess, "run", side_effect=inert), \
                    redirect_stdout(io.StringIO()):
                old = os.umask(0o077)
                try:
                    gate.main()
                finally:
                    os.umask(old)
            self.assertFalse(any(path.exists() for path in runtimes))
            events = (output_dir / "stages.jsonl").read_text()
            self.assertNotIn("untrusted-message", events)
            records = [json.loads(line) for line in events.splitlines()]
            self.assertEqual(records[-1]["passed"], len(tests))
            self.assertEqual({row["control"] for row in records if "control" in row}, {
                "offline", "wrong-network", "wrong-chain", "wrong-candidate", "wrong-daemon",
                "wrong-seal-position", "missing-2", "missing-3",
                "missing-4", "missing-5", "copy", "altered-seal", "original-after-controls",
            })
            self.assertEqual((proofs / "height-00002.nrt").read_bytes(), b"\x02")


if __name__ == "__main__":
    unittest.main()
