"""Local append, rollback move and corruption tests with real native digest tools."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import taira_deploy_history as history
import taira_retry as native
from taira_constants import GENESIS_HASH, NETWORK_ID, SLUGS, network_id_from_genesis_hash

NEW_ID = network_id_from_genesis_hash("7" * 64)
NONCE = "c" * 32
TIP = dict(height=2, hash="3" * 64)


def put(path, data):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    path.write_bytes(data)
    path.chmod(0o600)
    return hashlib.sha256(data).hexdigest()


def append(journals, header, body, *, sidecar=False):
    height = (journals / "blocks.hashes").stat().st_size // 32 + 1
    data = journals / "blocks.data"
    offset = data.stat().st_size
    if sidecar:
        offset = history.EVICTED
        put(journals / "da_blocks" / f"{height:020d}.norito", body)
    elif not body:
        offset = history.CHECKPOINT_OMITTED
    else:
        with data.open("ab") as out:
            out.write(body)
    with (journals / "blocks.index").open("ab") as out:
        out.write(struct.pack("<QQ", offset, len(body)))
    with (journals / "blocks.hashes").open("ab") as out:
        out.write(bytes.fromhex(header))
    put(journals / "blocks.count.norito", b"fixture marker")


class HistoryTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.output = self.root / "cutover"
        self.output.mkdir(mode=0o700)
        self.enterContext(patch.multiple(history, STATE=self.root / "state", SERVICE=self.root / "srv"))
        self.deploy = dict(config_release="a" * 40, current=dict(commit="c" * 40),
                           network_id=NETWORK_ID, state_root=str(history.STATE),
                           config_root=str(history.SERVICE), kura_hash_journal=history.JOURNALS[0])
        self.decision = dict(schema="taira.replay-decision.v1", decision="incompatible", network_id=NETWORK_ID,
                             commit="b" * 40, tips=[dict(role=slug, kura_tip=TIP.copy()) for slug in SLUGS])
        self.roots, self.destinations = [], []
        for role in SLUGS:
            state = history.STATE / role
            journals = state / Path(history.JOURNALS[0]).parent
            for name in ("blocks.data", "blocks.hashes", "blocks.index"):
                put(journals / name, b"")
            append(journals, GENESIS_HASH, b"first")
            append(journals, TIP["hash"], b"private-transaction-data")
            self.roots.append(journals)
            source = history.SERVICE / role / "releases" / self.deploy["config_release"] / "genesis"
            put(source / "genesis.json", b"signed-genesis")
            put(source / "genesis.sha256", (GENESIS_HASH + "\n").encode())
            guard = history.STATE / ".public-reset-control-v1" / role
            self.destinations.append(guard / "rollback" / NONCE / "state")

    def capture(self):
        return history.capture(self.output, self.deploy, self.decision)

    def move(self, capture):
        validators = []
        for target, row in zip(self.destinations, capture["validators"], strict=True):
            target.parent.mkdir(mode=0o700, parents=True)
            Path(row["state"]).rename(target)
            artifacts = [dict(role="genesis", **row["signed_genesis"]), dict(
                role="genesis_hash", sha256=hashlib.sha256((GENESIS_HASH + "\n").encode()).hexdigest()),
                dict(role="iroha3d", source_commit=self.deploy["current"]["commit"])]
            validators.append(dict(slug=row["role"], reset_guard=str(target.parents[2]), state_root=row["state"],
                                   initial_state=dict(state="admitted_release", value=dict(artifacts=artifacts))))
        self.inventory = dict(authorization_nonce=NONCE, previous_genesis_hash=GENESIS_HASH,
                              next_genesis_hash="7" * 64, revision=dict(commit=self.decision["commit"]),
                              validators=validators)
        self.completed = self.enterContext(patch.object(native, "completed_attempt",
            return_value=dict(inventory=self.inventory, sha256="e" * 64)))
        return self.destinations[0] / Path(capture["journal"]).parent

    def test_owner_replacement_decision_archives_like_a_replay_decision(self):
        self.decision.update(schema="taira.owner-replacement.v1", decision="approved")
        capture = self.capture()
        self.move(capture)
        self.assertEqual(history.verify_archive(self.output, capture, NEW_ID)["status"], "archived")

    def test_mixed_or_unknown_decisions_capture_nothing(self):
        for schema, decision in (("taira.owner-replacement.v1", "incompatible"),
                                 ("taira.replay-decision.v1", "approved"), ("other", "approved")):
            self.decision.update(schema=schema, decision=decision)
            with self.subTest(schema=schema), self.assertRaisesRegex(RuntimeError, "wrong Taira predecessor"):
                self.capture()
        self.assertFalse((self.output / "bpng-capture.json").exists())

    def test_live_and_late_appends_and_private_idempotent_receipt(self):
        append(self.roots[0], "5" * 64, b"early")
        # A suffix can be between the hash and index writes at initial capture.
        append(self.roots[1], "5" * 64, b"early")
        index = self.roots[1] / "blocks.index"
        pending = index.read_bytes()
        put(index, pending[:-16])
        capture = self.capture()
        self.assertEqual(capture["validators"][1]["tip"], TIP)
        put(index, pending)
        for root in self.roots[2:]:
            append(root, "5" * 64, b"early")
        append(self.roots[0], "9" * 64, b"late")
        retained = self.move(capture)

        def verify():
            return history.verify_archive(self.output, capture, NEW_ID)

        summary = verify()
        self.completed.assert_called_once_with({"runtime_root": str(self.root)}, self.output, required=True)
        self.assertEqual(summary["dataspace_id"], "8648377547929788715")
        self.assertEqual(summary["status"], "archived")
        self.assertEqual(summary["previous_network_id"], NETWORK_ID)
        self.assertEqual(summary["previous_commit"], self.deploy["current"]["commit"])
        self.assertEqual(summary["journal"], history.JOURNALS[0])
        self.assertEqual(summary["network_id"], NEW_ID)
        self.assertEqual([r["tip"]["height"] for r in summary["validators"]], [4, 3, 3, 3])
        self.assertEqual([r["state"] for r in summary["validators"]], list(map(str, self.destinations)))
        path = Path(summary["path"])
        before = path.stat()
        self.assertEqual(stat.S_IMODE(before.st_mode), 0o600)
        self.assertNotIn("private-transaction-data", path.read_text() + json.dumps(capture))
        files = json.loads(path.read_text())["validators"][0]["files"]
        for name in ("blocks.data", "blocks.index", "blocks.hashes", "blocks.count.norito"):
            body = (retained / name).read_bytes()
            self.assertEqual(files[name], dict(size=len(body), sha256=hashlib.sha256(body).hexdigest()))
        self.assertEqual(verify(), summary)
        self.assertTrue(os.path.samestat(before, path.stat()))

    def test_earlier_layout_retains_omissions_and_offloaded_bodies(self):
        self.deploy.pop("kura_hash_journal")
        for root in self.roots:
            append(root, "5" * 64, b"")
            append(root, "9" * 64, b"sidecar", sidecar=True)
            source = root.parent
            target = source.parent / "kura/blocks"
            target.parent.mkdir()
            source.rename(target)
        capture = self.capture()
        retained = self.move(capture)
        report = history.verify_archive(self.output, capture, NEW_ID)
        self.assertEqual(report["validators"][0]["checkpoint_omissions"], 1)
        put(retained / "da_blocks/00000000000000000004.norito", b"changed")
        with self.assertRaisesRegex(RuntimeError, "sidecar prefix"):
            history.verify_archive(self.output, capture, NEW_ID)

    def test_replaced_state_even_with_identical_files_is_rejected(self):
        capture = self.capture()
        self.move(capture)
        path = self.destinations[0]
        path.rename(self.root / "original")
        shutil.copytree(self.root / "original", path)
        with self.assertRaisesRegex(RuntimeError, "state was not retained"):
            history.verify_archive(self.output, capture, NEW_ID)
        self.assertFalse((self.output / "bpng-archive.json").exists())

    def test_retained_prefix_damage_with_an_unchanged_tip_is_rejected(self):
        capture = self.capture()
        append(self.roots[0], "5" * 64, b"late")
        root = self.move(capture)
        data = root / "blocks.data"
        original = data.read_bytes()
        put(data, b"x" + original[1:])
        with self.assertRaisesRegex(RuntimeError, "blocks.data prefix"):
            history.verify_archive(self.output, capture, NEW_ID)
        self.assertFalse((self.output / "bpng-archive.json").exists())
        put(data, original)
        self.assertEqual(history.verify_archive(self.output, capture, NEW_ID)["status"], "archived")

    def test_decision_anchor_genesis_and_header_disagreement_reject_capture(self):
        self.decision["tips"][0]["kura_tip"]["hash"] = "b" * 64
        with self.assertRaisesRegex(RuntimeError, "retained prefix"):
            self.capture()
        self.decision["tips"][0]["kura_tip"] = TIP
        path = self.roots[0] / "blocks.hashes"
        put(path, bytes.fromhex("9" * 64 + TIP["hash"]))
        with self.assertRaisesRegex(RuntimeError, "original Taira genesis"):
            self.capture()
        put(path, bytes.fromhex(GENESIS_HASH + TIP["hash"]))
        for i, root in enumerate(self.roots[1:]):
            append(root, ("d" if i == 0 else "f") * 64, b"fork")
        with self.assertRaisesRegex(RuntimeError, "histories disagree"):
            self.capture()
        self.assertFalse((self.output / "bpng-capture.json").exists())

    def test_completed_signed_inventory_must_bind_original_genesis_and_nonce(self):
        capture = self.capture()
        self.move(capture)
        self.inventory["authorization_nonce"] = "../another-directory"
        with self.assertRaisesRegex(RuntimeError, "completed Taira network"):
            history.verify_archive(self.output, capture, NEW_ID)
        self.inventory["authorization_nonce"] = NONCE
        self.inventory["validators"][0]["initial_state"]["value"]["artifacts"][0]["sha256"] = "f" * 64
        with self.assertRaisesRegex(RuntimeError, "prior genesis"):
            history.verify_archive(self.output, capture, NEW_ID)
        self.assertFalse((self.output / "bpng-archive.json").exists())

    def test_daemon_source_must_match_the_running_release_even_after_a_routine_update(self):
        capture = self.capture()
        self.move(capture)
        self.inventory["validators"][0]["initial_state"]["value"]["artifacts"][-1]["source_commit"] = "a"*40
        with self.assertRaisesRegex(RuntimeError, "daemon revision"):
            history.verify_archive(self.output, capture, NEW_ID)

    def test_unsafe_or_incomplete_original_journal_cannot_be_captured(self):
        path = self.roots[0] / "blocks.index"
        path.rename(self.root / "elsewhere")
        path.symlink_to(self.root / "elsewhere")
        with self.assertRaisesRegex(RuntimeError, "direct and absolute"):
            self.capture()
        path.unlink()
        put(path, b"short")
        with self.assertRaisesRegex(RuntimeError, "retained prefix"):
            self.capture()


if __name__ == "__main__":
    unittest.main()
