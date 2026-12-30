"""Offline retained-binary custody tests. No SSH, services, or runtime inputs."""
from __future__ import annotations

import contextlib
import copy
import os
from pathlib import Path
import stat
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
import taira_retained_release as owner
import taira_disk_capacity as capacity


class LiveReferenceDiagnosticTests(unittest.TestCase):
    def observe(self, result):
        import taira_retry
        with patch.object(taira_retry, "_retire_live_references", return_value=result) as scanner:
            try:
                return owner.no_live_references(["/selected/public/source"], [7],
                    file_identities=[{"path": "/selected/public/source/file", "identity": [1, 2]}])
            finally:
                scanner.assert_called_once_with(["/selected/public/source"], own_fds=[7],
                    file_identities=[{"path": "/selected/public/source/file", "identity": [1, 2]}])

    def test_live_reference_still_refuses_and_retains_exact_actor_kind_and_path(self):
        row = {"pid": 123, "kind": "maps", "target_root": "/selected/public/source/file"}
        with self.assertRaises(owner.RetainedReleaseError) as caught:
            self.observe({"passed": False, "references": [row]})
        detail = owner.decode(str(caught.exception).split(": ", 1)[1].encode())
        self.assertEqual(detail, {"reference_count": 1, "omitted_references": 0,
            "references": [{**row, "target_root_truncated": False,
                             "target_root_sha256": owner.sha(row["target_root"].encode())}]})

    def test_report_is_bounded_even_for_many_long_escaped_selected_paths(self):
        path = "/selected/" + "\n" * 4096
        rows = [{"pid": index + 1, "kind": "mount_alias", "target_root": path} for index in range(256)]
        with self.assertRaises(owner.RetainedReleaseError) as caught:
            self.observe({"passed": False, "references": rows})
        raw = str(caught.exception)
        self.assertLess(len(raw.encode()), 16 * 1024)
        self.assertNotIn("\n", raw)
        detail = owner.decode(raw.split(": ", 1)[1].encode())
        self.assertEqual(detail["reference_count"], 256)
        self.assertEqual(detail["omitted_references"], 248)
        self.assertEqual(len(detail["references"]), 8)
        for row in detail["references"]:
            self.assertEqual(row["target_root"], path[:256])
            self.assertTrue(row["target_root_truncated"])
            self.assertEqual(row["target_root_sha256"], owner.sha(path.encode()))

    def test_unrelated_process_metadata_never_enters_error(self):
        result = {"passed": False, "references": [{"pid": 123, "kind": "fd",
            "target_root": "/selected/public/source/file", "argv": "SECRET_MARKER"}],
            "environment": "SECRET_MARKER", "unrelated_path": "SECRET_MARKER"}
        with self.assertRaises(owner.RetainedReleaseError) as caught:
            self.observe(result)
        self.assertNotIn("SECRET_MARKER", str(caught.exception))

    def test_success_returns_original_census_without_changing_refusal_policy(self):
        result = {"passed": True, "references": [], "processes_examined": 157}
        self.assertIs(self.observe(result), result)


class RetainedReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix=".taira-retained-test-", dir=Path.home())
        self.root = Path(self.temp.name).resolve()
        self.root.chmod(0o700)
        self.bins = self.root / "release85" / "bin"
        self.bins.parent.mkdir(mode=0o700)
        self.bins.mkdir(mode=0o700)
        self.rows = []
        for index, name in enumerate(owner.NAMES):
            data = b"\x7fELF" + bytes([index + 1]) * 64
            path = self.bins / name
            path.write_bytes(data)
            path.chmod(0o755)
            info = path.stat()
            self.rows.append(dict(path=str(path), size=len(data), sha256=owner.sha(data), mode=0o755,
                                  identity=owner.identity(info), allocated_bytes=info.st_blocks * 512,
                                  parent_identity=owner.identity(self.bins.stat())[:2]))
        ref = lambda name: dict(path=str(self.root / name), sha256="a" * 64)
        self.plan = dict(schema=owner.SCHEMA, provider="ovh",
            controller=dict(commit="b" * 40, signer="C" * 40), guest_ssh={}, edge_ssh={},
            deployment=ref("deployment.json"), current_inventory=ref("assembly94/inventory.json"),
            units=[dict(path=f"/etc/systemd/system/iroha3d-taira-validator-{i}.service", sha256="d" * 64) for i in range(1, 5)],
            releases=[{name: ref(name + ".json") for name in ("inventory", "terminal", "binary_manifest", "source_manifest")}])
        self.deployment = dict(runtime_root=str(self.root))
        self.admission = dict(schema=owner.SCHEMA, plan_sha256=owner.sha(owner.canonical(self.plan)),
            deployment=self.deployment, rows=self.rows, sources=[dict(commit="e" * 40, tree="f" * 40)],
            source_files_read=False, runtime_files_read=False)
        self.intent = owner.retirement_intent(self.admission, "0" * 64)
        self.custody = self.root / "custody"
        self.custody.mkdir(mode=0o700)
        self.stack = contextlib.ExitStack()
        self.stack.enter_context(patch.object(owner, "inspect", return_value=self.admission))
        self.bindings = self.stack.enter_context(patch.object(owner, "current_bindings", return_value=set()))
        self.references = self.stack.enter_context(patch.object(owner, "no_live_references", return_value={"passed": True}))

    def tearDown(self):
        self.stack.close()
        self.temp.cleanup()

    def retire(self):
        return owner.retire_locked(self.plan, self.deployment, self.admission, self.intent, self.custody)

    def quarantines(self):
        return [Path(row["quarantine"]) for row in self.intent["rows"]]

    def test_complete_and_repeat_preserve_receipts(self):
        receipt = self.root / "retained-source-receipt.json"
        receipt.write_bytes(b"retained source identity")
        first = self.retire()
        self.assertEqual(first, self.retire())
        self.assertFalse(first["deployment_authorized"])
        self.assertEqual(first["files"], len(self.rows))
        self.assertEqual(list(self.bins.iterdir()), [])
        self.assertEqual(receipt.read_bytes(), b"retained source identity")

    def test_all_names_quarantined_before_any_unlink(self):
        original = os.unlink
        calls = []
        def unlink(path, *args, **kwargs):
            self.assertTrue(all(not Path(row["path"]).exists() for row in self.rows))
            calls.append(path)
            return original(path, *args, **kwargs)
        with patch.object(os, "unlink", side_effect=unlink):
            self.retire()
        self.assertEqual(len(calls), len(self.rows))

    def test_current_authority_changes_during_quarantine_unlinks_nothing(self):
        rename = owner.rename_exclusive
        def change(*args):
            rename(*args)
            if args[0].parent == self.bins:
                self.bindings.side_effect = owner.RetainedReleaseError("current unit authority changed")
        with patch.object(owner, "rename_exclusive", side_effect=change), patch.object(os, "unlink") as unlink:
            with self.assertRaisesRegex(ValueError, "unit authority"):
                self.retire()
            unlink.assert_not_called()
        self.assertEqual(sum(path.exists() for path in self.quarantines()), 1)

    def test_reference_appears_after_quarantine_unlinks_nothing(self):
        rename = owner.rename_exclusive
        def change(*args):
            rename(*args)
            if args[0].parent == self.bins:
                self.references.side_effect = owner.RetainedReleaseError("live descriptor")
        with patch.object(owner, "rename_exclusive", side_effect=change), patch.object(os, "unlink") as unlink:
            with self.assertRaisesRegex(ValueError, "live descriptor"):
                self.retire()
            unlink.assert_not_called()

    def test_old_name_recreated_after_rename_stops(self):
        rename = owner.rename_exclusive
        def change(source, *args):
            rename(source, *args)
            if source.parent == self.bins:
                source.write_bytes(b"replacement")
                source.chmod(0o755)
        with patch.object(owner, "rename_exclusive", side_effect=change), patch.object(os, "unlink") as unlink:
            with self.assertRaisesRegex(ValueError, "reappeared"):
                self.retire()
            unlink.assert_not_called()

    def test_changed_source_inode_stops_before_quarantine(self):
        path = Path(self.rows[0]["path"])
        replacement = path.with_name("replacement")
        replacement.write_bytes(path.read_bytes())
        replacement.chmod(0o755)
        os.replace(replacement, path)
        with self.assertRaisesRegex(ValueError, "identity"):
            self.retire()
        self.assertFalse(any(path.exists() for path in self.quarantines()))

    def test_same_size_rewrite_stops(self):
        Path(self.rows[0]["path"]).write_bytes(b"x" * self.rows[0]["size"])
        with self.assertRaises(ValueError):
            self.retire()

    def test_new_link_stops(self):
        os.link(self.rows[0]["path"], self.root / "outside-link")
        with self.assertRaisesRegex(ValueError, "custody"):
            self.retire()

    def test_unadmitted_sibling_stops_before_read(self):
        (self.bins / "secret.toml").write_bytes(b"never open")
        with patch.object(owner, "held", side_effect=AssertionError("must census first")):
            with self.assertRaisesRegex(ValueError, "sibling"):
                self.retire()

    def test_absent_without_delete_intent_stops(self):
        Path(self.rows[0]["path"]).unlink()
        with self.assertRaisesRegex(ValueError, "without durable deletion intent"):
            self.retire()

    def test_interrupted_unlink_resumes_from_durable_intent(self):
        original = os.unlink
        calls = 0
        def unlink(path, *args, **kwargs):
            nonlocal calls
            original(path, *args, **kwargs)
            calls += 1
            if calls == 1:
                raise RuntimeError("process interrupted after first unlink")
        with patch.object(os, "unlink", side_effect=unlink):
            with self.assertRaisesRegex(RuntimeError, "interrupted"):
                self.retire()
        self.assertEqual(sum(path.exists() for path in self.quarantines()), len(self.rows) - 1)
        self.assertTrue(self.retire()["retired"])

    def test_quarantine_corruption_on_resume_stops(self):
        with patch.object(owner, "marker", side_effect=RuntimeError("interrupted after rename")):
            with self.assertRaises(RuntimeError):
                self.retire()
        quarantine = self.quarantines()[0]
        quarantine.write_bytes(b"x" * self.rows[0]["size"])
        with patch.object(os, "unlink") as unlink:
            with self.assertRaises(ValueError):
                self.retire()
            unlink.assert_not_called()

    def test_replaced_parent_during_held_read_stops(self):
        path = Path(self.rows[0]["path"])
        with self.assertRaises((ValueError, FileNotFoundError)):
            with owner.held(path):
                self.bins.rename(self.bins.with_name("old-bin"))
                self.bins.mkdir(mode=0o700)

    def test_exclusive_rename_never_clobbers(self):
        original = Path(self.rows[0]["path"])
        destination = self.bins / "occupied"
        destination.write_bytes(b"preserve")
        fd = os.open(original, os.O_RDONLY)
        try:
            with self.assertRaisesRegex(ValueError, "exclusive quarantine"):
                owner.rename_exclusive(original, destination, fd)
        finally:
            os.close(fd)
        self.assertEqual(destination.read_bytes(), b"preserve")

    def test_public_bin_mode_0755_is_admitted(self):
        self.bins.chmod(0o755)
        owner.census(self.rows)
        self.assertTrue(self.retire()["retired"])

    def test_parent_replaced_after_quarantine_unlinks_nothing(self):
        moved = False
        def bindings(*args):
            nonlocal moved
            if not moved and all(not Path(row["path"]).exists() for row in self.rows):
                moved = True
                self.bins.rename(self.bins.with_name("original-bin"))
                self.bins.mkdir(mode=0o755)
            return set()
        self.bindings.side_effect = bindings
        with patch.object(os, "unlink") as unlink:
            with self.assertRaisesRegex(ValueError, "absent before deletion intent"):
                self.retire()
            unlink.assert_not_called()

    def test_current_private_record_rejected_before_read(self):
        plan = copy.deepcopy(self.plan)
        plan["current_inventory"]["path"] = str(self.root / "keys.toml")
        # Use the actual function, which setup normally replaces at the process seam.
        self.stack.close()
        with patch.object(owner, "pin_json", side_effect=AssertionError("private content read")):
            with self.assertRaisesRegex(ValueError, "public inventory namespace"):
                owner.current_bindings(plan, self.deployment)

    def test_all_native_roles_join_the_exact_ordered_release_receipt(self):
        release = dict(inventory=dict(path=str(self.root / "assembly85/inventory.json"), sha256="1" * 64),
            terminal=dict(path=str(self.root / "journal-v1/rolled-back" / ("2" * 64 + ".json")), sha256="3" * 64),
            binary_manifest=dict(path=str(self.root / "release85/verified-manifest.json"), sha256="4" * 64),
            source_manifest=dict(path=str(self.root / "source-transfer85/verified-manifest.json"), sha256="5" * 64))
        plan = {**self.plan, "releases": [release]}
        revision = dict(commit="a" * 40, tree="b" * 40, source_root="/opt/iroha/signed-source")
        roles = ("iroha3d", "iroha_cli", "sorafs_node", "kagami", "attachment_sanitizer",
                 "iroha_taira_connect", "taira_bootle_lantern_broker", "sorafs_governance_dag",
                 "sorafs_external_software_signer")
        artifacts = [dict(role=role, local_path=row["path"], sha256=row["sha256"], size=row["size"])
            for role, row in zip(roles, self.rows, strict=True)]
        inventory = dict(revision=revision, deployment_id="closed-release", authorization_nonce="nonce",
            validators=[dict(artifacts=artifacts)] * 4, edge=dict(artifacts=artifacts))
        terminal = dict(inventory_sha256="1" * 64, authorization_nonce="nonce", authorization_sha256="2" * 64)
        binary = dict(commit=revision["commit"], destination=str(self.bins), all_hashes_verified=True, activated=False,
            artifacts=[dict(name=Path(row["path"]).name, sha256=row["sha256"], size=row["size"]) for row in self.rows])
        source = {**revision, "clean": True, "signature_verified": True, "object_inventory_verified": True,
            "activated": False, "runtime_files_transferred": False, "runtime_files_included": False, "history_included": False}
        records = dict(zip((ref["path"] for ref in release.values()), (inventory, terminal, binary, source)))
        import taira_retry
        with patch.object(owner, "pin_json", side_effect=lambda ref: records[ref["path"]]), \
             patch.object(taira_retry, "_retire_validate_terminal") as native_admission:
            rows, sources = owner.authority_rows(plan, self.deployment)
            native_admission.assert_called_once()
            missing = artifacts.pop()
            with self.assertRaisesRegex(ValueError, "omits runtime binary role"):
                owner.authority_rows(plan, self.deployment)
            artifacts.append({**missing, "sha256": "0" * 64})
            with self.assertRaisesRegex(ValueError, "native artifact binding"):
                owner.authority_rows(plan, self.deployment)
            artifacts[-1] = missing
            binary["artifacts"].reverse()
            with self.assertRaisesRegex(ValueError, "ordered release binary roles"):
                owner.authority_rows(plan, self.deployment)
        self.assertEqual([Path(row["path"]).name for row in rows], list(owner.NAMES))
        self.assertEqual(sources, [dict(commit=revision["commit"], tree=revision["tree"])])

    def fake_archive(self, output, *, corrupt=False, incomplete=False):
        class Stream:
            def __init__(stream):
                stream.frames = [self.admission, {"archive_stream_verified": True, "admission_sha256": owner.sha(owner.canonical(self.admission))}]
                stream.index = 0
            def frame(stream):
                if incomplete and len(stream.frames) == 1:
                    raise ValueError("interrupted stream")
                return stream.frames.pop(0)
            def exact(stream, count):
                data = Path(self.rows[stream.index]["path"]).read_bytes()
                stream.index += 1
                return b"x" * count if corrupt else data
        @contextlib.contextmanager
        def session(route, envelope, modules, evidence):
            evidence.write_bytes(b"")
            evidence.chmod(0o600)
            yield Stream()
        with patch.object(owner, "session", side_effect=session):
            return owner.archive_local(self.plan, self.deployment, self.admission, {}, output)

    def test_archive_rereads_exact_bytes_before_completion(self):
        output = self.root / "archive"
        self.fake_archive(output)
        self.assertEqual(owner.verify_archive(output)[1], self.admission)
        for path in (output / "objects").iterdir():
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), 0o400)

    def test_corrupt_or_interrupted_archive_cannot_authorize_retirement(self):
        for label, kwargs in (("corrupt", {"corrupt": True}), ("interrupted", {"incomplete": True})):
            with self.subTest(label=label):
                output = self.root / label
                with self.assertRaises(ValueError):
                    self.fake_archive(output, **kwargs)
                self.assertFalse((output / "completed.json").exists())
                with self.assertRaises(ValueError):
                    owner.verify_archive(output)
        self.assertTrue(all(Path(row["path"]).exists() for row in self.rows))

    def test_missing_or_corrupt_backup_refuses_resume(self):
        output = self.root / "archive"
        self.fake_archive(output)
        obj = output / "objects/0000"
        obj.chmod(0o600)
        obj.write_bytes(b"z" * self.rows[0]["size"])
        obj.chmod(0o400)
        with self.assertRaisesRegex(ValueError, "digest"):
            owner.verify_archive(output)
        obj.unlink()
        with self.assertRaisesRegex(ValueError, "census"):
            owner.verify_archive(output)

    def test_metadata_capacity_excludes_binary_bytes(self):
        captured = []
        def allocation(path, payload, files, directories=0, *, reserve):
            self.assertEqual(reserve, owner.RETIRE_GUEST_RESERVE)
            captured.append((payload, files, directories))
            return {"allocations": [{"bytes": payload}]}, {}
        with patch.object(owner, "allocation", side_effect=allocation):
            owner.retirement_capacity(self.admission, "0" * 64)
            larger = copy.deepcopy(self.admission)
            for row in larger["rows"]:
                row["size"] += 1024**3
            owner.retirement_capacity(larger, "0" * 64)
        self.assertLess(abs(captured[1][0] - captured[0][0]), 1024)
        self.assertEqual(captured[0][1:], (3 * len(self.rows) + 12, 2))
        self.assertEqual(owner.RESERVE, 256 * 1024**2)
        self.assertEqual(owner.RETIRE_GUEST_RESERVE, 32 * 1024**2)

    def test_capacity_exact_and_minus_one_byte_or_inode(self):
        plan, _ = owner.retirement_capacity(self.admission, "0" * 64)
        required_bytes = sum(row["bytes"] for row in plan["allocations"])
        required_inodes = sum(row["inodes"] for row in plan["allocations"])
        for byte_delta, inode_delta, passed in ((0, 0, True), (-1, 0, False), (0, -1, False)):
            with self.subTest(byte_delta=byte_delta, inode_delta=inode_delta):
                result = capacity.evaluate(plan, inspect=lambda _: dict(device=1, anchor=str(self.root), fragment_bytes=4096,
                    available_bytes=required_bytes + byte_delta, available_inodes=required_inodes + inode_delta))
                self.assertEqual(result["passed"], passed)

    def test_failed_trim_does_not_claim_physical_capacity(self):
        import subprocess
        results = [subprocess.CompletedProcess([], 0, b"/\n", b""),
                   subprocess.CompletedProcess([], 0, b"", b""),
                   subprocess.CompletedProcess([], 1, b"", b"unsupported discard")]
        with patch.object(owner.subprocess, "run", side_effect=results) as run:
            result = owner.trim_and_observe(self.root)
        self.assertFalse(result["trim"]["passed"])
        self.assertFalse(result["physical_reclamation_claimed"])
        self.assertIn("available_bytes", result["guest_after"])
        self.assertEqual(run.call_args_list[-1].args[0], ["/usr/sbin/fstrim", "--verbose", "/"])

    def test_changed_runtime_mount_refuses_trim(self):
        import subprocess
        with patch.object(owner.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, b"/other\n", b"")) as run:
            with self.assertRaisesRegex(ValueError, "root filesystem"):
                owner.trim_and_observe(self.root)
        self.assertEqual(run.call_count, 1)

    def test_archive_stream_forwards_only_held_custody_descriptors(self):
        read_fd, write_fd = os.pipe()
        try:
            with patch.object(owner, "authority_locks", return_value=contextlib.nullcontext()), \
                 patch.object(owner, "inspect", return_value=self.admission) as inspect:
                owner.archive_stream(self.plan, self.deployment, self.admission, write_fd)
            self.assertEqual(len(inspect.call_args.kwargs["own_fds"]), len(self.rows))
            reader = owner.Reader(read_fd, timeout=1)
            self.assertEqual(reader.frame(), self.admission)
            for row in self.rows:
                self.assertEqual(owner.sha(reader.exact(row["size"])), row["sha256"])
            self.assertTrue(reader.frame()["archive_stream_verified"])
        finally:
            os.close(read_fd)
            os.close(write_fd)

    def test_current_binding_change_during_archive_has_no_completion(self):
        read_fd, write_fd = os.pipe()
        changed = copy.deepcopy(self.admission)
        changed["deployment"] = {"changed": True}
        try:
            with patch.object(owner, "authority_locks", return_value=contextlib.nullcontext()), \
                 patch.object(owner, "inspect", side_effect=[self.admission, changed]):
                with self.assertRaisesRegex(ValueError, "authority changed"):
                    owner.archive_stream(self.plan, self.deployment, self.admission, write_fd)
        finally:
            os.close(read_fd)
            os.close(write_fd)

    def test_existing_lock_replaced_during_flock_stops(self):
        journal = self.root / "journal-v1"
        journal.mkdir(mode=0o700)
        for path in (self.root / ".routine-update.lock", journal / "public-reset.lock"):
            path.write_bytes(b"")
            path.chmod(0o600)
        flock = owner.fcntl.flock
        def replace(fd, flags):
            flock(fd, flags)
            path = self.root / ".routine-update.lock"
            path.unlink()
            path.write_bytes(b"")
            path.chmod(0o600)
        with patch.object(owner.fcntl, "flock", side_effect=replace):
            with self.assertRaisesRegex(ValueError, "lock replaced"):
                with owner.authority_locks(self.deployment):
                    self.fail("replaced lock must not authorize work")

    def test_retirement_requires_existing_shared_lock_and_holds_it_through_work(self):
        journal = self.root / "journal-v1"; journal.mkdir(mode=0o700)
        lifecycle = self.root / "deployment"; lifecycle.mkdir(mode=0o700)
        for path in (self.root / ".routine-update.lock", journal / "public-reset.lock"):
            path.touch(mode=0o600)
        shared = lifecycle / ".deployment.lock"
        with patch.object(owner, "DEPLOYMENT_STATE_ROOT", lifecycle):
            with self.assertRaises(FileNotFoundError):
                with owner.authority_locks(self.deployment):
                    self.fail("missing owner lock must not authorize work")
            self.assertFalse(shared.exists())
            shared.touch(mode=0o600)
            competing = os.open(shared, os.O_RDWR)
            try:
                owner.fcntl.flock(competing, owner.fcntl.LOCK_EX | owner.fcntl.LOCK_NB)
                with self.assertRaises(BlockingIOError):
                    with owner.authority_locks(self.deployment):
                        self.fail("another lifecycle owner must exclude retirement")
                owner.fcntl.flock(competing, owner.fcntl.LOCK_UN)
                with owner.authority_locks(self.deployment):
                    with self.assertRaises(BlockingIOError):
                        owner.fcntl.flock(competing, owner.fcntl.LOCK_EX | owner.fcntl.LOCK_NB)
                owner.fcntl.flock(competing, owner.fcntl.LOCK_EX | owner.fcntl.LOCK_NB)
            finally:
                os.close(competing)

    def test_retirement_refuses_any_reset_owner_presence_without_reading_or_clearing(self):
        journal = self.root / "journal-v1"; journal.mkdir(mode=0o700)
        lifecycle = self.root / "deployment"; lifecycle.mkdir(mode=0o700)
        for path in (self.root / ".routine-update.lock", journal / "public-reset.lock",
                     lifecycle / ".deployment.lock"):
            path.touch(mode=0o600)
        marker = lifecycle / ".reset-owner.json"
        for kind in ("regular", "symlink", "directory"):
            if kind == "regular": marker.write_bytes(b"never read")
            elif kind == "symlink": marker.symlink_to(lifecycle / "absent")
            else: marker.mkdir(mode=0o700)
            with self.subTest(kind=kind), patch.object(owner, "DEPLOYMENT_STATE_ROOT", lifecycle), \
                 patch.object(owner, "read", side_effect=AssertionError("owner contents must stay unread")):
                with self.assertRaisesRegex(ValueError, "retained reset owner"):
                    with owner.authority_locks(self.deployment):
                        self.fail("durable owner must exclude retirement between native invocations")
                self.assertTrue(os.path.lexists(marker))
            if kind == "directory": marker.rmdir()
            else: marker.unlink()

    def test_current_bindings_protect_deployment_custody_and_only_query_validator_units(self):
        import json
        self.stack.close()
        roles = [f"taira-validator-{i}" for i in range(1, 5)]
        deployment = dict(provider="ovh", guest_ssh={}, edge_ssh={},
            runtime_root=str(self.root), state_root="/var/lib/taira",
            config_root="/srv/taira", current=dict(daemon=str(self.root / "current/bin/iroha3d_taira")),
            roles=roles)
        host = dict(service_root="/srv/taira/validator", state_root="/var/lib/taira/validator",
                    reset_guard="/var/lib/taira/guard", artifacts=[dict(local_path="/retained/binary")])
        inventory = dict(revision=dict(source_root="/retained/source"), validators=[host] * 4, edge=host)
        def unit(path, digest):
            index = int(Path(path).stem.removeprefix("iroha3d-taira-validator-"))
            command = [deployment["current"]["daemon"], "--config",
                       f"/srv/taira/taira-validator-{index}/current/config/{unit_filename}", "--sora"]
            return ("ExecStart=/usr/bin/python3 -c " + json.dumps("cmd=" + repr(command))).encode()
        def systemd(name, fields):
            self.assertEqual(fields, ("FragmentPath", "DropInPaths", "Job"))
            return dict(FragmentPath="/etc/systemd/system/" + name, DropInPaths="", Job="")
        completed = dict(deployment["current"], kind="completed-update")
        for fields, expected in (
            (dict(schema="taira.runtime-deployment.v1"), "config.toml"),
            (dict(schema="taira.runtime-deployment.v2", current=completed, config_filename="config.toml"), "config.toml"),
            (dict(schema="taira.runtime-deployment.v2", current=completed, config_filename="beacon.toml"), "beacon.toml"),
        ):
            with self.subTest(fields=fields), \
                 patch.object(owner, "pin_json", return_value={**deployment, **fields}) as pin, \
                 patch.object(owner, "read", side_effect=unit), \
                 patch.object(owner, "systemd_fields", side_effect=systemd) as probe:
                projected = owner.deployment_projection(self.plan)
                pin.return_value = inventory
                unit_filename = expected
                protected = owner.current_bindings(self.plan, projected)
                self.assertIn(str(owner.DEPLOYMENT_STATE_ROOT), protected)
                self.assertIn(str(self.root / "current/bin"), protected)
                self.assertIn("/retained/source", protected)
                self.assertIn("/retained/binary", protected)
                self.assertEqual(probe.call_count, 4)
                unit_filename = "config.toml" if expected == "beacon.toml" else "beacon.toml"
                with self.assertRaisesRegex(ValueError, "current daemon binding differs"):
                    owner.current_bindings(self.plan, projected)
                self.assertEqual(probe.call_count, 4)

    def test_retention_requires_one_bound_daemon_before_inspection_and_revalidation(self):
        self.stack.close()
        daemon = str(self.root / "current/bin/iroha3d_taira")
        roles = [f"taira-validator-{i}" for i in range(1, 5)]
        observed = dict(kind="observed-installation", commit="a" * 40, daemons={
            role: dict(command=f"/config/{role}/current/bin/iroha3d_taira",
                       resolved=f"/config/{role}/releases/{'a' * 40}/bin/iroha3d_taira",
                       sha256="b" * 64, size=2_000_000) for role in roles})
        v1 = dict(self.deployment, provider="ovh", guest_ssh={}, edge_ssh={}, state_root="/state",
                  config_root="/config", roles=roles, schema="taira.runtime-deployment.v1")
        v2 = dict(v1, schema="taira.runtime-deployment.v2", config_filename="beacon.toml")
        for record, current in (
            (v2, observed), (v2, dict(observed, daemon=daemon)),
            (v2, dict(observed, kind="completed-update", daemon=daemon)),
            (v2, dict(daemon=daemon)), (v2, dict(kind="completed-update")),
            (v2, dict(kind="completed-update", daemon="/elsewhere/iroha3d_taira")),
            (v1, dict(kind="completed-update", daemon=daemon)), (v1, {}), (v1, None),
        ):
            value = dict(record, current=current)
            with self.subTest(current=current), patch.object(owner, "pin_json", return_value=value) as pin:
                with self.assertRaisesRegex(owner.RetainedReleaseError, "current daemon"):
                    owner.deployment_projection(self.plan)
                with self.assertRaisesRegex(owner.RetainedReleaseError, "current daemon"):
                    owner.current_bindings(self.plan, value)
                pin.assert_called_once_with(self.plan["deployment"])

    def test_deployment_projection_requires_the_schema_defined_config(self):
        value = dict(self.deployment, provider="ovh", guest_ssh={}, edge_ssh={},
                     state_root="/state", config_root="/config", current={}, roles=[])
        for fields in (
            {},
            dict(schema="unknown", config_filename="config.toml"),
            dict(schema="taira.runtime-deployment.v1", config_filename="beacon.toml"),
            dict(schema="taira.runtime-deployment.v1", config_filename="config.toml"),
            dict(schema="taira.runtime-deployment.v2"),
            dict(schema="taira.runtime-deployment.v2", config_filename=None),
            dict(schema="taira.runtime-deployment.v2", config_filename="../config.toml"),
            dict(schema="taira.runtime-deployment.v2", config_filename="other.toml"),
        ):
            with self.subTest(fields=fields), \
                 patch.object(owner, "pin_json", return_value={**value, **fields}), \
                 self.assertRaisesRegex(ValueError, "deployment schema|config filename"):
                owner.deployment_projection(self.plan)

    def test_retirement_requires_ovh_deployment_and_validator_and_edge_bindings(self):
        plan = self.plan
        self.assertEqual(owner.validate_plan(plan)["provider"], "ovh")
        for change in ({"provider": "macstadium-dublin"}, {"backing_path": "/old"}):
            with self.assertRaisesRegex(ValueError, "closed approved plan"):
                owner.validate_plan(dict(plan, **change))
        value = dict(self.deployment, schema="taira.runtime-deployment.v1", provider="ovh", guest_ssh={}, edge_ssh={},
                     state_root="/state", config_root="/config",
                     current=dict(daemon=str(self.root / "current/bin/iroha3d_taira")), roles=[])
        with patch.object(owner, "pin_json", return_value=value):
            owner.deployment_projection(plan)
        for change in ({"provider": "macstadium-dublin"}, {"backing_ssh": {}}, {"edge_ssh": {"other": 1}}):
            with patch.object(owner, "pin_json", return_value=dict(value, **change)), self.assertRaisesRegex(
                    ValueError, "route binding differs"):
                owner.deployment_projection(plan)

    def test_retirement_refuses_non_ovh_architecture_before_assembly(self):
        with patch.object(owner.sys, "platform", "linux"), patch.object(owner.platform, "machine", return_value="aarch64"), \
             patch.object(owner.os, "geteuid", return_value=0), self.assertRaisesRegex(ValueError, "x86_64"):
            owner.remote(dict(operation="retire"))

    def test_maximum_enforced_metadata_fits_each_binary_operating_reserve(self):
        maximum = copy.deepcopy(self.admission)
        maximum["rows"] = [copy.deepcopy(self.rows[0]) for _ in range(owner.MAX_FILES)]
        maximum["rows"][0]["padding"] = ""
        base = len(owner.canonical(owner.retirement_intent(maximum, "0" * 64)))
        maximum["rows"][0]["padding"] = "x" * (owner.MAX_RECORD - base)
        self.assertEqual(len(owner.canonical(owner.retirement_intent(maximum, "0" * 64))), owner.MAX_RECORD)
        plan, _ = owner.retirement_capacity(maximum, "0" * 64)
        self.assertEqual(plan["allocations"][0]["bytes"], 26_435_428)
        self.assertLess(plan["allocations"][0]["bytes"], owner.RETIRE_GUEST_RESERVE)
        maximum["rows"][0]["padding"] += "x"
        with self.assertRaisesRegex(ValueError, "intent exceeds"):
            owner.retirement_capacity(maximum, "0" * 64)
        with self.assertRaisesRegex(ValueError, "bounded.*census"):
            owner.retirement_intent({**self.admission, "rows": self.rows * (owner.MAX_RELEASES + 1)}, "0" * 64)

    def test_large_fragment_metadata_peak_refuses_before_writes(self):
        large_bound = capacity.allocation_bound(3 * owner.MAX_RECORD + (3 * owner.MAX_FILES + 8) * 4096,
                                                 3 * owner.MAX_FILES + 12, 2, 65536)
        self.assertGreater(large_bound["bytes"], owner.RETIRE_GUEST_RESERVE)
        with patch.object(owner, "allocation", return_value=({"allocations": [large_bound]}, {"passed": True})):
            with self.assertRaisesRegex(ValueError, "rounded retirement metadata"):
                owner.retirement_capacity(self.admission, "0" * 64)

    def test_insufficient_binary_capacity_still_refuses(self):
        with patch.object(capacity, "evaluate", return_value={"passed": False}), \
             patch.object(owner, "fresh_directory") as mutation:
            with self.assertRaisesRegex(ValueError, "insufficient capacity"):
                owner.retirement_capacity(self.admission, "0" * 64)
            mutation.assert_not_called()

    def replace_archive_metadata(self, output):
        plan, admission, _ = owner.verify_archive(output)
        plan["controller"]["commit"] = "9" * 40
        admission["plan_sha256"] = owner.sha(owner.canonical(plan))
        complete = dict(schema=owner.SCHEMA, archive_complete=True,
            admission_sha256=owner.sha(owner.canonical(admission)), plan_sha256=admission["plan_sha256"],
            files=len(admission["rows"]), retirement_authorized=False)
        for name, value in (("plan.json", plan), ("admission.json", admission), ("completed.json", complete)):
            replacement = output / (name + ".replacement")
            replacement.write_bytes(owner.canonical(value))
            replacement.chmod(0o400)
            os.replace(replacement, output / name)
        return owner.verify_archive(output)

    def test_held_archive_refuses_valid_replacement_metadata_before_dispatch(self):
        output = self.root / "archive"
        self.fake_archive(output)
        original = owner.verify_archive(output)
        changed = self.replace_archive_metadata(output)
        self.assertNotEqual(original, changed)
        with self.assertRaisesRegex(ValueError, "digest"):
            with owner.held_archive(output, original):
                self.fail("replacement metadata reached dispatch")

    def test_held_archive_refuses_valid_replacement_metadata_after_dispatch(self):
        output = self.root / "archive"
        self.fake_archive(output)
        original = owner.verify_archive(output)
        with self.assertRaisesRegex(ValueError, "original verified metadata"):
            with owner.held_archive(output, original):
                self.replace_archive_metadata(output)

    def test_archive_provenance_authenticates_separate_execution_controller(self):
        archived = dict(commit="a" * 40, signer="C" * 40)
        execution = dict(commit="b" * 40, signer="C" * 40)
        calls = []
        def git(*args):
            calls.append(args)
            return (archived["signer"] + "\n").encode() if args[0] == "show" else b""
        result = owner.archive_controller_provenance(git, archived, execution)
        self.assertEqual(result["archive_controller"], archived)
        self.assertEqual(result["execution_controller"], execution)
        self.assertEqual(calls, [("verify-commit", archived["commit"]),
            ("show", "--no-patch", "--format=%GF", archived["commit"]),
            ("merge-base", "--is-ancestor", archived["commit"], execution["commit"])])
        with self.assertRaisesRegex(ValueError, "signers differ"):
            owner.archive_controller_provenance(git, archived, {**execution, "signer": "D" * 40})
        with self.assertRaisesRegex(ValueError, "signer differs"):
            owner.archive_controller_provenance(lambda *args: b"D" * 40, archived, execution)
        def unrelated(*args):
            if args[0] == "merge-base":
                raise owner.RetainedReleaseError("controller is not an ancestor")
            return git(*args)
        with self.assertRaisesRegex(ValueError, "not an ancestor"):
            owner.archive_controller_provenance(unrelated, archived, execution)

    def test_partial_record_write_resumes_exact_prefix(self):
        target = self.root / "progress.json"
        raw = owner.canonical({"step": "durable exact intent"})
        def partial(fd, data):
            os.write(fd, data[:7])
            raise OSError("interrupted partial write")
        with patch.object(owner, "write_all", side_effect=partial):
            with self.assertRaisesRegex(OSError, "partial write"):
                owner.write_new(target, raw)
        self.assertFalse(target.exists())
        self.assertEqual((self.root / ".progress.json.pending").read_bytes(), raw[:7])
        owner.write_new(target, raw)
        self.assertEqual(owner.read(target, mode=0o400), raw)
        self.assertFalse((self.root / ".progress.json.pending").exists())

    def test_fsync_before_record_publication_resumes(self):
        target = self.root / "progress.json"
        raw = owner.canonical({"step": "sealed but unpublished"})
        with patch.object(owner, "rename_exclusive", side_effect=OSError("publication interrupted")):
            with self.assertRaisesRegex(OSError, "publication interrupted"):
                owner.write_new(target, raw)
        pending = self.root / ".progress.json.pending"
        self.assertEqual(stat.S_IMODE(pending.stat().st_mode), 0o400)
        self.assertFalse(target.exists())
        owner.write_new(target, raw)
        self.assertEqual(owner.read(target, mode=0o400), raw)

    def test_publication_before_parent_fsync_revalidates_and_syncs(self):
        value = {"step": "published before parent sync"}
        target = self.root / "progress.json"
        fsync = os.fsync
        def fail_parent(fd):
            if stat.S_ISDIR(os.fstat(fd).st_mode):
                raise OSError("parent synchronization interrupted")
            return fsync(fd)
        with patch.object(os, "fsync", side_effect=fail_parent):
            with self.assertRaisesRegex(OSError, "parent synchronization"):
                owner.marker(self.root, "progress.json", value)
        self.assertEqual(owner.read(target, mode=0o400), owner.canonical(value))
        with patch.object(owner, "sync", wraps=owner.sync) as sync:
            owner.marker(self.root, "progress.json", value)
        sync.assert_called_once_with(self.root)

    def test_foreign_pending_record_is_preserved_and_refused(self):
        pending = self.root / ".progress.json.pending"
        pending.write_bytes(b"foreign bytes")
        pending.chmod(0o600)
        with self.assertRaisesRegex(ValueError, "pending record differs"):
            owner.write_new(self.root / "progress.json", b"intended longer bytes")
        self.assertEqual(pending.read_bytes(), b"foreign bytes")
        self.assertFalse((self.root / "progress.json").exists())

    def test_partial_initial_intent_recovers_without_touching_binaries(self):
        def partial(fd, data):
            os.write(fd, data[:19])
            raise OSError("partial initial intent")
        with patch.object(owner, "write_all", side_effect=partial):
            with self.assertRaisesRegex(OSError, "partial initial intent"):
                self.retire()
        self.assertTrue(all(Path(row["path"]).exists() for row in self.rows))
        self.assertFalse(any(path.exists() for path in self.quarantines()))
        self.assertTrue(self.retire()["retired"])

    def test_complete_release_count_respects_the_retained_file_bound(self):
        releases = []
        for index in range(owner.MAX_FILES // len(owner.NAMES) + 1):
            release = copy.deepcopy(self.plan["releases"][0])
            release["inventory"]["sha256"] = f"{index:064x}"
            releases.append(release)
        owner.validate_plan({**self.plan, "releases": releases[:-1]})
        with self.assertRaisesRegex(ValueError, "retained releases"):
            owner.validate_plan({**self.plan, "releases": releases})

    def test_plan_rejects_unknown_fields_duplicates_and_traversal(self):
        owner.validate_plan(self.plan)
        for change in (lambda p: p.update(private_config="forbidden"),
                       lambda p: p["releases"].append(copy.deepcopy(p["releases"][0])),
                       lambda p: p["deployment"].update(path=str(self.root) + "/../private")):
            plan = copy.deepcopy(self.plan)
            change(plan)
            with self.assertRaises(ValueError):
                owner.validate_plan(plan)


if __name__ == "__main__":
    unittest.main()
