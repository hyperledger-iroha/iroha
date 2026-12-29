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
SUMMARY = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3 filtered out; finished in 0.01s"


def output(name):
    lines = ["running 1 test", f"test {name} ... ", "untrusted-message-must-not-be-retained"]
    if name == gate.PREFIX:
        lines.append("GOVERNED_ACTIVATION_PREFIX validators=4 drafted=iroha.governance.parliament.anonymous.v1 "
                     + "attempt=" + "aa" * 32 + " scheduled=false selection=" + "bb" * 32
                     + " c10_draft=" + "cc" * 32)
    if name == gate.CANDIDATE:
        lines.append("BALLOT_STAGE stage=signed_genesis testing=true activation=false")
    if name in (gate.PULSE, gate.ACTIVATION):
        stages = gate.STAGES if name == gate.ACTIVATION else gate.STAGES[:3]
        counters = {
            "native_genesis": " validators=4 height=1",
            "native_install": " validators=4 height=5",
            "pulse_verified": " validators=4 height=7",
            "citizens": " count=24",
            "proposal_stored": " validators=4",
            "sortition": " bodies=7 citizens=24",
            "registrations_checked": " accepted=3 refused=2",
            "open_restart": " validators=4",
            "casts_checked": " accepted=2 submissions=3",
            "closed": " validators=4 accepted=2 quorum=false",
            "closed_restart": " validators=4",
            "signed_genesis": " testing=true activation=true",
            "activation_consent": " signatures=4",
            "candidate_scheduled": " height=10",
            "candidate_attested": " validators=4",
            "candidate_activated": " height=20",
            "casting_opened": " findings=6 stamp_bits=28 window_ms=1800000",
            "replayed": " blocks=5 committed_duplicates=0",
        }
        lines.extend(f"BALLOT_STAGE stage={stage}{counters.get(stage, '')}" for stage in stages)
    if name == gate.ACTIVATION:
        replay = next(i for i, line in enumerate(lines) if "stage=replayed " in line)
        lines.insert(replay, f"BALLOT_REPLAY_PINS chain=local network={NETWORK} height=21 position=7")
        lines.append("ANONYMOUS_PARLIAMENT_BALLOT validators=4 accepted=2 aye=1 nay=1 "
                     "quorum=false closed=true restarted=4")
        lines.append("GOVERNED_ACTIVATION_COMPLETE validators=4 addition=iroha.governance.parliament.anonymous.v1 "
                     + "change_set=" + "ab" * 32 + " height=20")
    return lines + ["ok", SUMMARY]


class ActivationRunner(unittest.TestCase):
    def test_exact_libtest_result_surrounds_the_only_selected_case(self):
        name = gate.GROUP + "helper"
        entered = f"test {name} ... "
        inline = ["running 1 test", entered + "ok", SUMMARY]
        self.assertTrue(gate.case_verdict(name, 0, ["", *inline, ""])["passed"])
        # With --nocapture a first diagnostic may share the libtest status line.
        pulse = output(gate.PULSE)
        pulse[1:4] = [pulse[1] + pulse[3]]
        self.assertTrue(gate.case_verdict(gate.PULSE, 0, pulse)["passed"])
        for broken in (
            inline[1:], ["running 2 tests", *inline[1:]],
            [inline[0], entered, SUMMARY], [inline[0], entered + "ignored, disabled", SUMMARY],
            [inline[0], entered + "FAILED", "ok", SUMMARY],
            [inline[0], entered, "test other::case ... ok", SUMMARY],
            [*inline[:-1], "ok", SUMMARY], [*inline, "unexpected partial tail"],
            [*inline[:-1], SUMMARY.partition("3 filtered")[0]],
            [*inline[:-1], SUMMARY + " damaged"],
            [*inline[:-1], SUMMARY.replace("1 passed", "0 passed")],
        ):
            with self.subTest(broken=broken):
                self.assertFalse(gate.case_verdict(name, 0, broken)["passed"])

    def test_prefix_requires_the_current_addition_and_complete_unique_nonschedule(self):
        lines = output(gate.PREFIX)
        self.assertTrue(gate.case_verdict(gate.PREFIX, 0, lines)["passed"])
        for bad in (lines[3].partition(" c10_draft=")[0], lines[3].replace("anonymous", "unrelated"),
                    lines[3] + " scheduled=true", lines[3].replace("attempt=", "attempt=0")):
            self.assertFalse(gate.case_verdict(gate.PREFIX, 0, [*lines[:3], bad, *lines[4:]])["passed"])
        self.assertFalse(gate.case_verdict(gate.PREFIX, 0, [*lines[:4], *lines[3:]])["passed"])

    def test_every_stage_is_required_and_only_stable_fields_are_retained(self):
        lines = output(gate.ACTIVATION)
        row = gate.case_verdict(gate.ACTIVATION, 0, lines)
        self.assertTrue(row["passed"])
        self.assertNotIn("untrusted-message", json.dumps(row))
        for line in lines:
            if line.startswith(("BALLOT_", "GOVERNED_", "ANONYMOUS_PARLIAMENT_BALLOT")):
                broken = lines.copy()
                broken.remove(line)
                self.assertFalse(gate.case_verdict(gate.ACTIVATION, 0, broken)["passed"])
        for bad in (["skipping"], ["sandboxed"], [" Compiling dependency"], [SUMMARY]):
            self.assertFalse(gate.case_verdict(gate.ACTIVATION, 0, [*lines[:-2], *bad, *lines[-2:]])["passed"])
        self.assertFalse(gate.case_verdict(gate.ACTIVATION, 1, lines)["passed"])
        self.assertFalse(gate.case_verdict(gate.PULSE, 0, lines)["passed"])
        self.assertFalse(gate.case_verdict(gate.PREFIX, 0, output(gate.PREFIX)[3:])["passed"])
        self.assertFalse(gate.case_verdict(gate.CANDIDATE, 0, ["running 0 tests"])["passed"])

    def test_replay_pins_and_completion_must_follow_their_network_transitions(self):
        for marker, offset in (("BALLOT_REPLAY_PINS", -1), ("BALLOT_REPLAY_PINS", 1),
                               ("ANONYMOUS_PARLIAMENT_BALLOT", -1),
                               ("GOVERNED_ACTIVATION_COMPLETE", -1)):
            lines = output(gate.ACTIVATION)
            index = next(i for i, line in enumerate(lines) if line.startswith(marker))
            lines.insert(index + offset, lines.pop(index))
            row = gate.case_verdict(gate.ACTIVATION, 0, lines)
            self.assertFalse(row["passed"])
            self.assertNotIn("pins", row)

    def test_signed_genesis_consent_window_and_duplicate_counters_cannot_be_substituted(self):
        for marker, bad in (
            ("refused=2", "refused=1"), ("signatures=4", "signatures=0 signatures=4"),
            ("submissions=3", "submissions=2"), ("findings=6", "findings=5"),
            ("aye=1 nay=1", "aye=2 nay=0"), ("restarted=4", "restarted=3"),
            ("bodies=7 citizens=24", "bodies=7 citizens=25"), ("quorum=false", "quorum=true"),
            ("24", "25"), ("height=5", "height=6"), ("height=7", "height=8"),
            ("height=21 position", "height=20 position"), ("open_restart validators=4", "open_restart validators=3"),
            ("height=21 position", f"height={1 << 64} position"), ("position=7", f"position={1 << 32}"),
            ("position=7", "position=07"), ("position=7", "position=７"),
            ("activation=true", "activation=false"), ("signatures=4", "signatures=3"),
            ("attested validators=4", "attested validators=3"), ("height=20", "height=7"),
            ("height=20", "height=true"), ("stamp_bits=28", "stamp_bits=1"),
            ("window_ms=1800000", "window_ms=1"), ("committed_duplicates=0", "committed_duplicates=2"),
        ):
            lines = [line.replace(marker, bad) for line in output(gate.ACTIVATION)]
            self.assertFalse(gate.case_verdict(gate.ACTIVATION, 0, lines)["passed"])
        lines = [line.replace("activation=false", "activation=true") for line in output(gate.CANDIDATE)]
        self.assertFalse(gate.case_verdict(gate.CANDIDATE, 0, lines)["passed"])

    def test_chain_pins_and_wrong_chain_control_keep_the_canonical_ascii_grammar(self):
        def verdict(label):
            lines = [line.replace("chain=local ", f"chain={label} ") for line in output(gate.ACTIVATION)]
            return gate.case_verdict(gate.ACTIVATION, 0, lines)

        for chain in ("a", "9", "CHAIN.a_b:c-1", "a" * 128, "0" + ":" * 126 + "Z"):
            with self.subTest(chain=chain):
                self.assertEqual(verdict(chain)["pins"][0], chain)
                other = gate.wrong_chain(chain)
                self.assertNotEqual(other, chain)
                self.assertEqual(len(other), len(chain))
                self.assertEqual(verdict(other)["pins"][0], other)
        for chain in ("", "a" * 129, "-chain", "chain_", ":a", "a.", "a b", "a/b", "aé1", "a\0b"):
            with self.subTest(chain=chain):
                self.assertFalse(verdict(chain)["passed"])
                with self.assertRaisesRegex(ValueError, "invalid replay chain"):
                    gate.wrong_chain(chain)

    def test_wrong_network_is_a_checked_literal_with_the_same_marked_byte(self):
        other = gate.wrong_network(NETWORK)
        self.assertEqual(other, "hash:22C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#7CA2")
        self.assertEqual(gate.wrong_network(other), NETWORK)

    def test_empty_duplicated_or_unrecognized_discovery_fails(self):
        listed = f"{gate.PULSE}: test\n".encode()
        for data in (b"", listed * 2, listed + b"governed_activation::bad-name: test\n"):
            result = subprocess.CompletedProcess([], 0, data)
            with patch.object(subprocess, "run", return_value=result), self.assertRaises(ValueError):
                gate.discover(Path("unused"), {}, True)

    def test_source_cases_follow_explicit_paths_nested_modules_and_ignore_attributes(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "core_api.rs").write_text(
                '#[path = "other.rs"] mod unrelated;\n#[path = "activation.rs"] mod governed_activation;'
            )
            (root / "activation.rs").write_text(
                '/* #[test] fn decoy() {} */\n'
                'const TEXT: &str = r#"#[test] fn fake() {}"#;\n'
                '#[test] fn first() {}\n#[cfg(unix)] #[path = "nested.rs"] pub(crate) mod harness;'
            )
            nested = root / "nested.rs"
            nested.write_text(
                '#[cfg(test)] mod checks { #[tokio::test] #[ignore = "needs native tools"] '
                'async fn new_case() {} }'
            )
            cases, sources = gate.source_cases(root)
            self.assertEqual(cases, {gate.GROUP + "first": False, gate.GROUP + "harness::checks::new_case": True})
            self.assertEqual(sources["nested.rs"], gate.fingerprint(nested))
            nested.write_text("#[test] fn first() {} #[test] fn first() {}")
            with self.assertRaisesRegex(ValueError, "invalid activation test"):
                gate.source_cases(root)
            nested.write_text("mod implicit;")
            with self.assertRaisesRegex(ValueError, "explicit path"):
                gate.source_cases(root)

    def test_stale_binary_missing_a_helper_or_changing_ignore_status_fails(self):
        ignored = {gate.PULSE, gate.CANDIDATE, gate.ACTIVATION}
        tests = [*ignored, gate.PREFIX, gate.GROUP + "helper"]
        expected = {name: name in ignored for name in tests}
        gate.check_inventory(expected, tests, ignored)
        for names, skips in ((tests[:-1], ignored), (tests + [gate.GROUP + "stale"], ignored),
                             (tests, ignored | {tests[-1]}), (tests, ignored - {gate.PULSE})):
            with self.assertRaisesRegex(ValueError, "current source"):
                gate.check_inventory(expected, names, skips)

    def test_failed_activation_and_post_replay_drift_publish_no_unverified_files(self):
        cases = {gate.PREFIX: False, gate.CANDIDATE: True, gate.PULSE: True, gate.ACTIVATION: True}
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp).resolve()
            for tool in [*gate.TOOLS.values(), *gate.EXAMPLES, "core_api"]:
                (home / tool).write_bytes(b"test-only")
                (home / tool).chmod(0o700)

            def run(binary, name, ignored, env):
                if name == gate.ACTIVATION:
                    folder = Path(env["IROHA_PARLIAMENT_PUBLIC_REPLAY_DIR"])
                    if failure == "partial":
                        (folder / "unexpected").write_text("untrusted-message")
                        return gate.case_verdict(name, 0, output(name)[:-2])
                    (folder / "proofs").mkdir()
                    for file in ("proofs/height-00001.nrt", "verified.json", "closed.nrt", "sealed-board.nrt"):
                        (folder / file).write_bytes(b"test-only")
                return gate.case_verdict(name, 0, output(name))

            def drift(reader, folder, *args):
                verified = gate.public_files(folder)
                (folder / "closed.nrt").write_bytes(b"changed")
                return verified

            for failure, message in (("partial", "failed governed cases"), ("drift", "public evidence changed")):
                out = home / failure
                argv = ["runner", "--core-api", str(home / "core_api"), "--examples", str(home),
                        "--bin-dir", str(home), "--out", str(out)]
                with self.subTest(failure=failure), patch.dict(os.environ, {"HOME": str(home)}, clear=True), \
                        patch.object(sys, "argv", argv), patch.object(gate, "run_case", side_effect=run), \
                        patch.object(gate, "source_cases", return_value=(cases, {})), \
                        patch.object(gate, "discover", side_effect=[list(cases), list(cases)[1:]]), \
                        patch.object(gate, "replay", side_effect=drift), redirect_stdout(io.StringIO()):
                    old = os.umask(0o077)
                    try:
                        with self.assertRaisesRegex(ValueError, message):
                            gate.main()
                    finally:
                        os.umask(old)
                    self.assertEqual(list(out.iterdir()), [out / "stages.jsonl"])
                    events = (out / "stages.jsonl").read_text()
                    self.assertNotIn("untrusted-message", events)
                    self.assertNotIn("public_sha256", events)

    def test_inert_run_discovers_new_tests_and_controls_without_retaining_custody(self):
        with tempfile.TemporaryDirectory() as temp:
            home = Path(temp).resolve()
            for tool in [*gate.TOOLS.values(), *gate.EXAMPLES, "core_api"]:
                (home / tool).write_bytes(b"test-only")
                (home / tool).chmod(0o700)
            output_dir = home / "evidence"
            archive = output_dir / "public-replay"
            proofs = archive / "proofs"
            expected, sources = gate.source_cases(gate.ROOT / "integration_tests/tests")
            ignored = {name for name, skip in expected.items() if skip}
            tests = set(expected)
            self.assertIn(gate.GROUP + "harness::tests::the_harness_notice_is_a_valid_committed_policy", tests)
            self.assertTrue(any("::committee_status::status_observation_tests::" in name for name in tests))
            seen, runtimes = set(), []
            damage = {}
            controls = {1: "genesis", 10: "schedule", 20: "activation", 21: "seal", 22: "opening",
                        23: "clock", 24: "first-cast", 25: "second-cast", 26: "closure"}
            casts = [
                {"height": 24, "input_index": 2, "vote_code": 0, "nullifier": "cd" * 128,
                 "envelope_digest": "31" * 64},
                {"height": 25, "input_index": 1, "vote_code": 1, "nullifier": "ef" * 128,
                 "envelope_digest": "71" * 64},
            ]
            receipt = json.dumps({
                "chain": "local", "network_id": NETWORK, "seal": {"height": 21, "position": 7, "timestamp_ms": 5},
                "blocks": 5, "accepted": 2, "casts": casts, "rejected_duplicate": 0, "rejected_outside_window": 0,
                "ballots_verified": 2, "other_scope_ballots": 0, "result_root": "ab" * 64,
                "closure": {"network_id": NETWORK,
                            "proposal_content_id": "ab" * 32, "proposal_digest": "ce" * 64,
                            "governance_attempt_id": "01" * 32, "election_attempt_id": "02" * 32,
                            "body_instance_id": "03" * 32, "body_role": "policy-jury",
                            "scope": "04" * 64, "profile_id": "05" * 64, "policy_hash": "06" * 64,
                            "list_digest": "07" * 64, "registration_mapping_digest": "08" * 64,
                            "corpus_root": "09" * 64, "outcome": {"kind": "no_quorum", "detail": None},
                            "narrow": False,
                            "opening_anchor": {"height": 22, "position": 0, "timestamp_ms": 9},
                            "casting_clock_height": 23,
                            "casting_clock_timestamp_ms": 10, "casting_window_ms": 1800000,
                            "closing_ms": 1800010,
                            "closure_anchor": {"height": 26, "position": 1, "timestamp_ms": 1800011},
                            "seats": 3, "accepted_ballots": 2, "aye": 1, "nay": 1, "abstain": 0},
            }).encode()

            def inert(args, *, env, **kwargs):
                self.assertEqual(env["CARGO_BUILD_JOBS"], "1")
                self.assertEqual(env["IROHA_TEST_SKIP_BUILD"], "1")
                self.assertNotIn("PRIVATE_TEST_VALUE", env)
                if args[1] == gate.ACTIVATION:
                    self.assertEqual(Path(env["IROHA_PARLIAMENT_PUBLIC_REPLAY_DIR"]), archive)
                else:
                    self.assertNotIn("IROHA_PARLIAMENT_PUBLIC_REPLAY_DIR", env)
                if "--list" in args:
                    names = ignored if "--ignored" in args else tests
                    data = "".join(f"{name}: test\n" for name in names).encode()
                    return subprocess.CompletedProcess(args, 0, data)
                if "--offline" in args:
                    chain, network, source = args[3:6]
                    self.assertEqual(args[6], "--governed")
                    change, daemon = args[7:9]
                    scheduled, activated = args[9:11]
                    opened, closed = map(Path, args[11:13])
                    self.assertEqual(closed, archive / "closed.nrt")
                    source = Path(source)
                    failure = None
                    if chain != "local":
                        self.assertEqual(chain, gate.wrong_chain("local"))
                        failure = b"proof breaks authenticated instance"
                    elif network != NETWORK:
                        failure = b"genesis differs from the configured network"
                    elif change != "ab" * 32:
                        failure = b"wrong candidate change set"
                    elif daemon != gate.fingerprint(home / "iroha3d"):
                        failure = b"wrong candidate daemon"
                    elif scheduled != "10":
                        failure = b"wrong candidate scheduling height"
                    elif activated != "20":
                        failure = b"wrong candidate activation height"
                    elif opened.read_bytes() != b"test-sealed":
                        failure = b"archived open board differs from the pre-cast board"
                    elif args[-1] != "7":
                        failure = b"ballot receipt disagrees with its board or anchor"
                    else:
                        faults = []
                        for height in range(1, 27):
                            path = source / f"height-{height:05}.nrt"
                            if not path.exists():
                                faults.append(height)
                                failure = f"block {height} is not available".encode()
                            elif path.read_bytes() != bytes([height]):
                                faults.append(height)
                                self.assertEqual(path.read_bytes(), bytes([height ^ 1]))
                                failure = damage.get(
                                    height, f"certified height {height}: canonical proof checksum mismatch".encode()
                                )
                        if faults:
                            self.assertNotEqual(source, proofs)
                            self.assertEqual(len(faults), 1)
                            self.assertIn(faults[0], controls)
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
                    (archive / "closed.nrt").write_bytes(b"test-closed")
                    (archive / "sealed-board.nrt").write_bytes(b"test-sealed")
                    for height in range(1, 27):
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
            self.assertEqual(records[1]["source_sha256"], sources)
            self.assertEqual(records[-1]["passed"], len(tests))
            self.assertEqual({row["control"] for row in records if "control" in row}, {
                "offline", "wrong-network", "wrong-chain", "wrong-candidate", "wrong-daemon",
                "wrong-scheduling-height", "wrong-activation-height",
                "wrong-open-board", "wrong-seal-position", "copy", "original-after-controls",
                *(f"missing-{height}" for height in controls),
                *(f"altered-{label}" for label in controls.values()),
            })
            self.assertEqual((proofs / "height-00021.nrt").read_bytes(), bytes([21]))
            replayed, = (row["authenticated_replay"] for row in records if "authenticated_replay" in row)
            self.assertEqual(replayed["duplicate"], "no_committed_duplicate")
            self.assertEqual(replayed["casts"], casts)
            self.assertEqual((replayed["scheduled"], replayed["activated"]), (10, 20))
            pins = ("local", NETWORK, "21", "7", "ab" * 32, "10", "20", gate.fingerprint(home / "iroha3d"))
            observed = {"blocks": "5", "committed_duplicates": "0"}
            env = {"CARGO_BUILD_JOBS": "1", "IROHA_TEST_SKIP_BUILD": "1"}
            with patch.object(subprocess, "run", side_effect=inert):
                damage[21] = b"reading certified height 21: permission denied"
                with self.assertRaisesRegex(ValueError, "altered-seal"):
                    gate.replay(home, archive, pins, env, lambda _: None, observed)
                damage.clear()
                damage[26] = b"certified height 23: canonical proof checksum mismatch"
                with self.assertRaisesRegex(ValueError, "altered-closure"):
                    gate.replay(home, archive, pins, env, lambda _: None, observed)
                damage.clear()
                (archive / "sealed-board.nrt").write_bytes(b"")
                with self.assertRaisesRegex(ValueError, "offline"):
                    gate.replay(home, archive, pins, env, lambda _: None, observed)
                (archive / "sealed-board.nrt").write_bytes(b"test-sealed")
                original = receipt
                receipt = json.dumps({**json.loads(original), "rejected_duplicate": 1,
                                      "ballots_verified": 3}).encode()
                (archive / "verified.json").write_bytes(receipt)
                committed = []
                gate.replay(home, archive, pins, env, committed.append,
                            {**observed, "committed_duplicates": "1"})
                self.assertEqual(committed[-1]["authenticated_replay"]["duplicate"], "committed_rejection")
                receipt = original
            for changed, reason in (
                ({"account": "untrusted-message"}, "closure fields"),
                ({"body_role": "confirmation-jury"}, "jury or outcome"),
                ({"narrow": 0}, "jury or outcome"),
                ({"narrow": True}, "jury or outcome"),
                ({"outcome": "no_quorum"}, "jury or outcome"),
                ({"outcome": {"kind": "no_quorum"}}, "jury or outcome"),
                ({"outcome": {"kind": "rejected", "detail": None}}, "jury or outcome"),
                ({"outcome": {"kind": "no_quorum", "detail": None, "voter": "private"}}, "jury or outcome"),
                ({"proposal_content_id": "ab" * 64}, "closure identity"),
                ({"proposal_digest": "ab" * 32}, "closure identity"),
                ({"list_digest": "FF" * 64}, "closure identity"),
                ({"scope": {"account": "private"}}, "closure identity"),
            ):
                with self.subTest(closure=changed):
                    broken = json.loads(receipt)
                    broken["closure"].update(changed)
                    (archive / "verified.json").write_text(json.dumps(broken))
                    with self.assertRaisesRegex(ValueError, reason):
                        gate.replay(home, archive, pins, {}, self.fail, observed)
            broken = json.loads(receipt)
            del broken["closure"]["corpus_root"]
            (archive / "verified.json").write_text(json.dumps(broken))
            with self.assertRaisesRegex(ValueError, "closure fields"):
                gate.replay(home, archive, pins, {}, self.fail, observed)
            for changed in (
                {"height": 23}, {"height": 25}, {"height": True}, {"input_index": -1},
                {"input_index": 1 << 32}, {"input_index": False}, {"vote_code": 1}, {"vote_code": False},
                {"nullifier": casts[1]["nullifier"]}, {"nullifier": "f" * 255},
                {"envelope_digest": casts[1]["envelope_digest"]}, {"envelope_digest": "FF" * 64},
                {"account": "untrusted-message"},
            ):
                with self.subTest(field=next(iter(changed))):
                    broken = {**json.loads(receipt), "casts": [{**casts[0], **changed}, casts[1]]}
                    (archive / "verified.json").write_text(json.dumps(broken))
                    with self.assertRaisesRegex(ValueError, "inconsistent replay casts"):
                        gate.replay(home, archive, pins, {}, self.fail, observed)
            for changed, reason in (
                (receipt.replace(b'"result_root": "' + b"ab" * 64 + b'"', b'"result_root": null'), "inconsistent"),
                (receipt.replace(b'"nay": 1', b'"nay": true'), "integer"),
                (receipt.replace(b'"nay": 1', b'"nay": 0, "nay": 1'), "duplicate"),
                (receipt.replace(b'"position": 1', b'"position": 4294967296'), "anchor"),
                (receipt.replace(b'"position": 0', b'"position": false'), "anchor"),
                (receipt.replace(b'"timestamp_ms": 5', b'"timestamp_ms": 10'), "inconsistent"),
                (receipt.replace(b'"timestamp_ms": 9', b'"timestamp_ms": 11'), "inconsistent"),
                (receipt.replace(b'"timestamp_ms": 9', b'"timestamp_ms": true'), "integer"),
                (receipt.replace(b'"chain":', b'"unexpected": 1, "chain":'), "unexpected"),
                (receipt.replace(b'"closure": {"network_id": "' + NETWORK.encode(),
                                 b'"closure": {"network_id": "' + gate.wrong_network(NETWORK).encode()),
                 "independently observed network"),
            ):
                (archive / "verified.json").write_bytes(changed)
                with self.assertRaisesRegex(ValueError, reason):
                    gate.replay(home, archive, pins, {}, self.fail, observed)
            (archive / "verified.json").write_bytes(receipt)
            with self.assertRaisesRegex(ValueError, "inconsistent replay counters"):
                gate.replay(home, archive, pins, {}, self.fail, {**observed, "committed_duplicates": "1"})
            (archive / "unexpected").touch()
            with self.assertRaisesRegex(ValueError, "unexpected public"):
                gate.public_files(archive)
            (archive / "unexpected").unlink()
            (proofs / "height-00001.nrt").unlink()
            (proofs / "height-00001.nrt").symlink_to(proofs / "height-00002.nrt")
            with self.assertRaisesRegex(ValueError, "linked"):
                gate.public_files(archive)


if __name__ == "__main__":
    unittest.main()
