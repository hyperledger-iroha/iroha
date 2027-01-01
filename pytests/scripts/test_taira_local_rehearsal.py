"""Controls of the local Taira cutover rehearsal that need no Iroha binary."""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
import taira_local_rehearsal as rehearsal  # noqa: E402
from taira_local_rehearsal import Refusal  # noqa: E402

VECTOR = json.loads((ROOT / "fixtures/sccp/evm_calldata_v1.json").read_bytes())["deployment"]


class Scratch(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.tmp)


class FirstBootTests(Scratch):
    def setUp(self):
        super().setUp()
        self.records, self.log = self.tmp / "sumeragi-records", self.tmp / "sumeragi-installation.log"

    def decide(self):
        return rehearsal.start_decision(self.tmp, self.records, self.log)

    def test_token_is_used_once_and_only_without_history(self):
        token = self.tmp / "sumeragi-first-boot"
        with self.assertRaisesRegex(Refusal, "neither"):
            self.decide()
        token.touch()
        self.assertEqual(self.decide(), ["--sumeragi-assert-fresh-key"])
        self.assertFalse(token.exists())
        self.records.mkdir()
        self.assertEqual(self.decide(), [])
        token.touch()
        with self.assertRaisesRegex(Refusal, "beside signing history"):
            self.decide()
        self.assertTrue(token.exists())

    def test_token_with_content_or_a_link_is_refused(self):
        token = self.tmp / "sumeragi-first-boot"
        token.write_text("x")
        with self.assertRaisesRegex(Refusal, "not an empty token"):
            self.decide()
        token.unlink()
        token.symlink_to(self.tmp / "elsewhere")
        with self.assertRaisesRegex(Refusal, "not an empty token"):
            self.decide()


class ImageTests(Scratch):
    def test_manifest_sees_bytes_modes_names_and_links(self):
        root = self.tmp / "store"
        root.mkdir()
        (root / "a").write_bytes(b"one")
        (root / "a").chmod(0o600)
        first = rehearsal.manifest(root)
        for change, undo in (
                (lambda: (root / "a").write_bytes(b"two"), lambda: (root / "a").write_bytes(b"one")),
                (lambda: (root / "a").chmod(0o640), lambda: (root / "a").chmod(0o600))):
            change()
            self.assertEqual(rehearsal.changes(first, rehearsal.manifest(root)), ["a"])
            undo()
            self.assertEqual(rehearsal.changes(first, rehearsal.manifest(root)), [])
        (root / "b").symlink_to("a")
        self.assertEqual(rehearsal.changes(first, rehearsal.manifest(root)), ["b"])

    def test_clone_shares_no_inode_and_never_overwrites(self):
        root, copy = self.tmp / "store", self.tmp / "copy"
        root.mkdir()
        (root / "a").write_bytes(b"one")
        rehearsal.clone(root, copy)
        self.assertEqual(rehearsal.manifest(root), rehearsal.manifest(copy))
        self.assertNotEqual((root / "a").stat().st_ino, (copy / "a").stat().st_ino)
        with self.assertRaises(Refusal):
            rehearsal.clone(root, copy)

    def test_history_must_agree_and_keep_its_prefix(self):
        journal = self.tmp / "blocks.hashes"
        journal.write_bytes(bytes(32) + b"\x01" * 32)
        a, b = rehearsal.hash_journal(journal)
        self.assertEqual(rehearsal.agreed_history([[a], [a, b], [a, b], [a]]), [a, b])
        with self.assertRaisesRegex(Refusal, "different blocks"):
            rehearsal.agreed_history([[a, b], [b]])
        self.assertEqual(rehearsal.preserved([a], [a, b], 1)["new_blocks"], 1)
        with self.assertRaisesRegex(Refusal, "changed"):
            rehearsal.preserved([b], [a, b], 1)
        with self.assertRaisesRegex(Refusal, "fewer than"):
            rehearsal.preserved([a], [a, b], 2)
        journal.write_bytes(bytes(33))
        with self.assertRaisesRegex(Refusal, "32-byte"):
            rehearsal.hash_journal(journal)


class ProbeTests(unittest.TestCase):
    CONFIG = {"status": "ready", "node_identity": {"network_id": "n"}}
    REPLAY = {"outcome": "matched", "tip_height": 7, "replayed_to": 7, "divergence": None,
              "missing_height": None, "start": {"source": "snapshot", "height": 7}}
    SAFETY = {"root_height": 7, "records": 2}

    def test_complete_reports_pass(self):
        row = rehearsal.check_probes(self.CONFIG, self.REPLAY, self.SAFETY, 7)
        self.assertEqual((row["tip_height"], row["root_height"], row["records"]), (7, 7, 2))

    def test_early_replay_needs_a_certified_suffix_or_the_native_genesis_reason(self):
        reason = (b"check-replay: no usable snapshot (A snapshot without certified complete-State authority "
                  b"requires original signed-genesis and certified-history execution); replaying from signed genesis")
        genesis = {**self.REPLAY, "start": {"source": "genesis", "height": 0}}
        earlier = {**self.REPLAY, "start": {"source": "snapshot", "height": 2}}
        self.assertEqual(rehearsal.early_replay_start(earlier, 7, b""), earlier["start"])
        self.assertEqual(rehearsal.early_replay_start(genesis, 7, reason), genesis["start"])
        for replay, message in ((self.REPLAY, reason), (genesis, b""), (genesis, b"snapshot missing"),
                                ({**genesis, "replayed_to": 6}, reason), ({**earlier, "missing_height": 4}, b"")):
            with self.subTest(replay=replay, message=message), self.assertRaises(Refusal):
                rehearsal.early_replay_start(replay, 7, message)

    def test_each_incomplete_report_is_refused(self):
        for config, replay, safety in (
                ({**self.CONFIG, "status": "pending"}, self.REPLAY, self.SAFETY),
                (self.CONFIG, {**self.REPLAY, "outcome": "diverged"}, self.SAFETY),
                (self.CONFIG, {**self.REPLAY, "replayed_to": 6}, self.SAFETY),
                (self.CONFIG, {**self.REPLAY, "tip_height": 6, "replayed_to": 6}, self.SAFETY),
                (self.CONFIG, self.REPLAY, {**self.SAFETY, "root_height": None}),
                (self.CONFIG, self.REPLAY, {**self.SAFETY, "records": 0})):
            with self.subTest(config=config, replay=replay, safety=safety), self.assertRaises(Refusal):
                rehearsal.check_probes(config, replay, safety, 7)

    def test_only_an_unreadable_genesis_counts_as_the_cutover_refusal(self):
        reason = b"error: cannot read signed genesis: invalid tag\n"
        row = rehearsal.refused_history(1, b"", reason)
        self.assertFalse(row["typed_report"])
        self.assertTrue(row["reason"].startswith("cannot read signed genesis"))
        self.assertTrue(rehearsal.refused_history(1, b'{"outcome":"conflict"}', reason)["typed_report"])
        for code, stderr in ((0, reason), (1, b"signed genesis belongs to another network"), (1, b"")):
            with self.subTest(code=code, stderr=stderr), self.assertRaises(Refusal):
                rehearsal.refused_history(code, b"", stderr)


class RouteTests(unittest.TestCase):
    CAPABILITIES = {
        "network_id": VECTOR["taira_network_id"], "consensus_instance": VECTOR["consensus_instance"],
        "current_generation": {"generation": 7, "start_height": 1, "deadline_ms": 1_801_209_600_000,
                               "committee_root": list(bytes.fromhex(VECTOR["constructor_args"][2 + 6 * 64:2 + 7 * 64]))}}

    def test_address_matches_the_shared_contract_vector(self):
        action = rehearsal.registration(self.CAPABILITIES, {"network": "ethereum_mainnet"}, 10 ** 18)
        payload = action["payload"]
        self.assertEqual(bytes(payload["deployment"]["deployment"]["address"]).hex(), VECTOR["address"][2:])
        self.assertEqual((payload["revision"], payload["max_wrapped_supply"]), (1, str(10 ** 18)))
        self.assertEqual(payload["initial_committee"]["until_ms"], 1_801_209_600_000)

    def test_bytes_keep_the_form_of_the_cli(self):
        self.assertEqual(rehearsal.like(b"\x01\xff", [0]), [1, 255])
        self.assertEqual(rehearsal.like(b"\x01\xff", "0xaa"), "0x01ff")
        self.assertEqual(rehearsal.like(b"\x01\xff", "aa"), "01ff")
        with self.assertRaises(Refusal):
            rehearsal.word("aabb")

    def test_activation_reads_both_json_forms(self):
        for value in ("staged", {"activation": "staged", "detail": None}):
            self.assertEqual(rehearsal.activation_of({"revisions": {"1": {"activation": value}}}), "staged")
        self.assertIsNone(rehearsal.activation_of({"revisions": {}}))

    def test_operator_client_changes_only_the_signer(self):
        text = 'chain = "c"\n[account]\npublic_key = "old"\nprivate_key_file = "old.key"\n'
        changed = rehearsal.operator_client(text, "ed0120AA", Path("/run/new.key"))
        self.assertEqual(changed, 'chain = "c"\n[account]\npublic_key = "ed0120AA"\nprivate_key_file = "/run/new.key"\n')
        with self.assertRaises(Refusal):
            rehearsal.operator_client(text + 'public_key = "second"\n', "x", Path("/k"))


class ProcessTests(Scratch):
    def network(self):
        for name in ("logs", "home", "tmp"):
            (self.tmp / name).mkdir()
        return rehearsal.Network(self.tmp, rehearsal.Bounds(1, 1))

    def test_balance_uses_only_the_account_owners_client(self):
        net = self.network()
        citizens = net.root / rehearsal.CITIZENS
        citizens.mkdir(parents=True)
        (citizens / "citizens.json").write_text(json.dumps({
            "citizenship_asset_id": "xor",
            "citizens": [
                {"account_id": "payer", "client_config_file": "payer.toml"},
                {"account_id": "recipient", "client_config_file": "recipient.toml"},
            ],
        }))
        release = mock.sentinel.release
        with mock.patch.object(net, "iroha", return_value=b'{"quantity": "7"}') as query:
            self.assertEqual(net.balance(release, "recipient"), "7")
            with self.assertRaisesRegex(Refusal, "balance owner"):
                net.balance(release, "unknown")
        query.assert_called_once_with(release, citizens / "recipient.toml", "ledger", "asset", "get",
                                      "--definition", "xor", "--account", "recipient")

    def test_governance_needs_healthy_network_time_on_each_peer(self):
        net = self.network()
        ready = {
            "enforcement_mode": "reject", "fallback": False, "sample_count": 3, "peer_count": 3,
            "health": {"healthy": True, "min_samples_ok": True, "offset_ok": True, "confidence_ok": True},
        }
        with mock.patch.object(net, "status", return_value=ready) as status:
            self.assertTrue(net.time_ready())
            self.assertEqual(status.call_args_list, [mock.call(p, "/v1/time/now") for p in rehearsal.PEERS])
        for bad in ({"fallback": True}, {"enforcement_mode": "warn"}, {"sample_count": 0},
                    {"peer_count": 2}, {"sample_count": True}, {"health": None},
                    {"health": {**ready["health"], "min_samples_ok": False}}):
            replies = [ready] * 3 + [{**ready, **bad}]
            with self.subTest(bad=bad), mock.patch.object(net, "status", side_effect=replies):
                self.assertFalse(net.time_ready())
        with mock.patch.object(net, "status", return_value={}):
            self.assertFalse(net.time_ready())

    def test_snapshot_location_follows_kura_and_overlay_is_temporary(self):
        net = self.network()
        net.root.mkdir(parents=True)
        config = net.config(1)
        config.write_text('[kura]\nstore_dir = "custom/peer1"\n')
        self.assertEqual(net.snapshots(1), net.root / "custom/peer1/snapshot")
        before = rehearsal.manifest(net.root)
        selected = self.tmp / 'empty "snapshot"'
        selected.mkdir()
        overlays = []

        def check_probe(args, **options):
            overlay = Path(args[args.index("--config") + 1])
            overlays.append(overlay)
            self.assertEqual(rehearsal.tomllib.loads(overlay.read_text()), {
                "extends": str(config), "snapshot": {"store_dir": str(selected)},
            })
            self.assertNotIn("SNAPSHOT_STORE_DIR", options["env"])
            raise subprocess.TimeoutExpired(args, 1)

        with mock.patch.object(subprocess, "run", side_effect=check_probe), self.assertRaises(subprocess.TimeoutExpired):
            net.probe(mock.Mock(bin=self.tmp), 1, ["--check-replay"], snapshots=selected)
        self.assertFalse(overlays[0].exists())
        self.assertEqual(rehearsal.manifest(net.root), before)

    def test_teardown_ends_own_children_and_no_other_process(self):
        net = self.network()
        sleeper = [sys.executable, "-c", "import time; time.sleep(60)"]
        with subprocess.Popen(sleeper) as foreign:
            try:
                for peer in rehearsal.PEERS:
                    net.children[peer] = subprocess.Popen(sleeper)
                own = list(net.children.values())
                net.abandon()
                self.assertTrue(all(child.returncode is not None for child in own))
                self.assertEqual(net.children, {})
                self.assertIsNone(foreign.poll())
            finally:
                foreign.kill()

    def test_waits_are_bounded(self):
        with mock.patch.dict(rehearsal.WAIT, {"settle": 0.05}):
            began = time.monotonic()
            with self.assertRaisesRegex(Refusal, "timeout while waiting for nothing"):
                rehearsal.Bounds(1, 1).until("settle", "nothing", lambda: False, 0.01)
            self.assertLess(time.monotonic() - began, 5)
        with self.assertRaisesRegex(Refusal, "--max-minutes"):
            rehearsal.Bounds(0, 1).seconds("start")

    def test_signer_copy_is_private_and_leaves_the_source(self):
        net = self.network()
        folder = net.root / "runtime/taira-runtime-signers"
        folder.mkdir(parents=True)
        source = folder / "peer2.private_key"
        source.write_bytes(b"k" * rehearsal.SIGNER_BYTES)
        descriptor = net.signer(2)
        try:
            info = os.fstat(descriptor)
            self.assertEqual((info.st_mode & 0o777, info.st_nlink, info.st_size), (0o600, 1, 71))
            self.assertEqual(os.read(descriptor, 100), source.read_bytes())
            os.ftruncate(descriptor, 0)
            self.assertEqual(source.stat().st_size, 71)
        finally:
            os.close(descriptor)

    def test_children_get_no_credentials_and_no_proxy(self):
        with mock.patch.dict(os.environ, {"PRIVATE_KEY": "x", "https_proxy": "http://proxy.invalid"}):
            env = rehearsal.environment(self.tmp)
        self.assertNotIn("PRIVATE_KEY", env)
        self.assertEqual(env["https_proxy"], "http://127.0.0.1:9")

    def test_logged_misbehaviour_fails_a_phase(self):
        net = self.network()
        with mock.patch.object(net, "marks", return_value=[]):
            log = self.tmp / "logs/idle-candidate-peer1.log"
            log.write_text("ordinary\n")
            net.clean("idle-candidate")
            log.write_text("sumeragi: evidence of misbehaviour\n")
            with self.assertRaisesRegex(Refusal, "misbehaviour"):
                net.clean("idle-candidate")


class SourceTextTests(unittest.TestCase):
    """The harness reads these native texts and constants, so a rename must fail here."""

    def test_native_texts_still_exist(self):
        for path, text in (
                ("crates/iroha_core/src/sumeragi/node.rs", rehearsal.MISBEHAVIOUR),
                ("crates/iroha_core/src/sumeragi/node.rs", "sumeragi: the instance halted"),
                ("crates/irohad/src/replay_check.rs", rehearsal.OLD_GENESIS),
                ("crates/iroha_core/src/smartcontracts/isi/sccp/governance.rs", "ParliamentBallotUnavailable"),
                ("crates/iroha_core/src/smartcontracts/isi/sccp/risk.rs", "light client is not usable"),
                ("crates/iroha_data_model/src/sccp/registry.rs", f'"{rehearsal.FOUNDED_ROUTE}"'),
                ("crates/iroha_data_model/src/sccp/registry.rs", f'"{rehearsal.ETHEREUM_ROUTE}"')):
            with self.subTest(path=path, text=text):
                self.assertIn(text, (ROOT / path).read_text())


class CommandTests(Scratch):
    def test_a_failed_run_leaves_evidence_and_no_key_material(self):
        run, empty = self.tmp / "run", self.tmp / "bin"
        empty.mkdir()
        child = subprocess.run(
            [sys.executable, "-B", ROOT / "scripts/taira_local_rehearsal.py", "replacement", "--former-bin", empty,
             "--candidate-bin", empty, "--run", run], capture_output=True, text=True, timeout=60)
        self.assertEqual(child.returncode, 1, child.stderr)
        evidence = json.loads((run / "evidence.json").read_bytes())
        self.assertFalse(evidence["accepted"])
        self.assertIn("iroha3d_taira", evidence["failure"])
        self.assertEqual({path.name for path in run.iterdir()}, {"evidence.json", "logs"})

    def test_an_existing_run_directory_is_never_reused(self):
        keep = self.tmp / "keep"
        keep.write_text("mine")
        child = subprocess.run(
            [sys.executable, "-B", ROOT / "scripts/taira_local_rehearsal.py", "pre-cutover", "--stores", self.tmp,
             "--candidate-bin", self.tmp, "--run", self.tmp], capture_output=True, text=True, timeout=60)
        self.assertEqual(child.returncode, 1)
        self.assertIn("new absolute path", child.stderr)
        self.assertEqual(keep.read_text(), "mine")


class CaseFlowTests(Scratch):
    """Run every case against stand-in programs. This tests the harness, not Iroha."""

    def release(self, layout):
        folder = self.tmp / f"release-{layout}"
        folder.mkdir()
        text = (ROOT / "pytests/scripts/taira_local_rehearsal_fake.py").read_text()
        marker = 'LAYOUT, SCRIPTS = 0, ""'
        self.assertEqual(text.count(marker), 1)
        text = f"#!{sys.executable} -B\n" + text.replace(marker, f"LAYOUT, SCRIPTS = {layout}, {str(ROOT / 'scripts')!r}")
        for program in rehearsal.PROGRAMS:
            (folder / program).write_text(text)
            (folder / program).chmod(0o755)
        return folder

    def rehearse(self, case, *options, code=0):
        run = self.tmp / "run"
        child = subprocess.run(
            [sys.executable, "-B", ROOT / "scripts/taira_local_rehearsal.py", case, "--run", run, "--max-minutes", "4",
             "--idle-seconds", "1", *options], capture_output=True, text=True, timeout=300)
        failure = run / "logs/failure.txt"
        self.assertEqual(child.returncode, code, child.stdout + child.stderr
                         + (failure.read_text() if failure.exists() else ""))
        self.assertEqual({path.name for path in run.iterdir()}, {"evidence.json", "logs"})
        return json.loads((run / "evidence.json").read_bytes())

    def both(self):
        return "--former-bin", self.release(1), "--candidate-bin", self.release(2)

    def test_update_checks_restarts_refuses_and_goes_back(self):
        evidence = self.rehearse("update", *self.both())
        steps = {row["step"]: row for row in evidence["steps"]}
        self.assertTrue(all(row["passed"] for row in steps.values()))
        for image in ("idle", "load"):
            self.assertGreaterEqual(steps[f"{image}: coordinated start on the candidate"]["history"]["new_blocks"], 20)
            refusal = steps[f"{image}: the former release refuses the newer records"]
            self.assertEqual(refusal["corrupt_record_named"], [True] * 4)
        self.assertEqual(steps["rollback: the former release continues its store"]["commits"], ["fake1"])

    def test_update_fails_when_the_former_release_accepts_newer_records(self):
        same = self.release(2)
        evidence = self.rehearse("update", "--former-bin", same, "--candidate-bin", same, "--blocks", "2", code=1)
        self.assertFalse(evidence["accepted"])
        self.assertEqual(evidence["steps"][-1]["step"], "idle: the former release refuses the newer records")
        # The stand-in runs on without a halt. It writes records only when somebody asks for its status.
        self.assertIn("neither ended nor reported a corrupt record", evidence["failure"])

    def test_pre_cutover_needs_the_genesis_reason_and_keeps_the_originals(self):
        for old in (True, False):
            with self.subTest(old=old):
                stores = self.tmp / f"stores-{old}"
                for name in "abcd":
                    folder = stores / name / "storage/blocks/canonical"
                    folder.mkdir(parents=True)
                    (folder / "blocks.hashes").write_bytes(bytes(64))
                    if old:
                        (folder / "old-format").touch()
                before = rehearsal.manifest(stores)
                binaries = self.tmp / "release-2"
                binaries = binaries if binaries.exists() else self.release(2)
                evidence = self.rehearse("pre-cutover", "--candidate-bin", binaries, "--stores", stores,
                                         code=0 if old else 1)
                self.assertEqual(sum("typed_report" in row for row in evidence["steps"]), 4 if old else 0)
                self.assertEqual(rehearsal.manifest(stores), before)
                shutil.rmtree(self.tmp / "run")

    def test_replacement_reports_missing_activation_as_open(self):
        evidence = self.rehearse("replacement", *self.both())
        self.assertTrue(any("Route activation was not shown" in text for text in evidence["open"]))
        self.assertEqual(evidence["steps"][-1]["commits"], ["fake1"])

    def test_replacement_activates_with_owner_supplied_light_client(self):
        actions = self.tmp / "light-client.json"
        actions.write_text('[{"action": "initialize_light_client", "payload": {}}]')
        evidence = self.rehearse("replacement", *self.both(), "--light-client-actions", actions)
        self.assertEqual(evidence["open"], [])
        row = next(row for row in evidence["steps"] if row["step"] == "the operator activates the route")
        self.assertEqual(row["activation"], "bidirectional")


if __name__ == "__main__":
    unittest.main()
