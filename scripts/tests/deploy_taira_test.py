"""Offline end-to-end controller and host selection tests. No network or service access."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import deploy_taira as deploy
import taira_deploy_host as host
import taira_validator_unit as units

NETWORK = deploy.constants.NETWORK_ID
REV = "a" * 40
OLD = "b" * 40
PORTS = [8080, 8081, 8082, 8083]
RENDERER = hashlib.sha256((SCRIPTS / "taira_validator_unit.py").read_bytes()).hexdigest()
DIGESTS = {name: ("%064x" % i) for i, (name, _) in enumerate(host.guest.UPDATE_BINARIES, 1)}
NEXT = deploy.constants.network_id_from_genesis_hash("1"*64)


def installation():
    return dict(schema="taira.runtime-deployment.v2", provider="ovh", network_id=NETWORK,
                public_origin=host.ORIGIN, config_root=str(host.CONFIG), config_release=OLD,
                runtime_root=str(host.RUNTIME), state_root=str(host.STATE), ports=PORTS,
                genesis_manifest=str(host.RUNTIME / "run/network/genesis.json"), roles=list(host.ROLES),
                replay_floor=120, renderer_sha256=RENDERER, config_filename="beacon.toml",
                kura_hash_journal=host.JOURNALS[0], current=dict(kind="observed-installation", commit=OLD,
                daemons={r: dict(command=f"/srv/taira/{r}/current/bin/iroha3d_taira",
                                 resolved=f"/srv/taira/{r}/releases/{OLD}/bin/iroha3d_taira",
                                 size=1200000, sha256="3"*64) for r in host.ROLES}))


def incompatible_plan(record, result_sha):
    rows = [dict(name=name, package=package, size=2_000_000, sha256=DIGESTS[name])
            for name, package in host.guest.UPDATE_BINARIES]
    plan = dict(schema="taira.daemon-update.plan.v2", deployment=record, commit=REV, network_id=NETWORK,
                operation="update-"+"3"*32, units=[{"role": role} for role in host.ROLES], artifacts=rows,
                retained_predecessor={}, guest_sha256="0"*64, runner_sha256="1"*64, capacity_sha256="2"*64,
                renderer_sha256=RENDERER, secret_contents_read=False, transaction_submission=False,
                python_transaction_submission=False, build_result_path="/owner/result.json", build_result_sha256=result_sha)
    decision = dict(schema="taira.replay-decision.v1", decision="incompatible", reason=host.guest.HISTORY_CONFLICT,
                    network_id=NETWORK, commit=REV, operation=plan["operation"],
                    deployment_sha256=host.guest.deployment_digest(record),
                    tips=[dict(role=r, kura_tip=dict(height=124, hash="b"*64)) for r in host.ROLES])
    return plan, decision


def archive_summary(output):
    nonce = "2"*32
    rows = [dict(role=role, tip=dict(height=124, hash="b"*64), checkpoint_omissions=0,
                 state=str(host.STATE / ".public-reset-control-v1" / role / "rollback" / nonce / "state"))
            for role in host.ROLES]
    return dict(status="archived", previous_network_id=NETWORK, network_id=NEXT, dataspace_id="8648377547929788715",
                previous_commit=OLD, journal=host.JOURNALS[0],
                path=str(output / "bpng-archive.json"), authorization_nonce=nonce, validators=rows)


class Controller(unittest.TestCase):
    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.directory = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.state = self.directory / "operator"
        self.args = deploy.parser().parse_args(["--state-dir", str(self.state)])
        stack.enter_context(deploy.controller_lock(self.state))
        self.profile = dict(signer="3" * 40, zig_sha256="4"*64, cargo_zigbuild_sha256="5"*64, base_port=8080,
                            identity=str(self.directory / "identity"), known_hosts=str(self.state / "ovh_known_hosts"),
                            edge_user="taira")
        Path(self.profile["identity"]).touch()
        self.pin = Path(self.profile["known_hosts"])
        self.pin.write_bytes(b"[51.161.218.175]:2222 ssh-ed25519 sample\n")
        self.pin.chmod(0o600)
        self.approve = stack.enter_context(patch.object(deploy, "approve_settings", return_value=self.profile))
        self.signed = stack.enter_context(patch.object(deploy, "signed_sources"))
        self.head = stack.enter_context(patch.object(deploy.build, "signed_head", return_value=(REV, self.profile["signer"])))
        self.validate_pin = stack.enter_context(patch.object(deploy.retry, "validate_ovh_known_hosts"))
        self.local = stack.enter_context(patch.object(deploy, "local"))
        self.remote = stack.enter_context(patch.object(deploy, "remote"))
        self.remote.return_value = {"action": "adopt", "deployment": installation()}
        result = self.directory / "result.json"
        deploy.retry.write_public(result, {"commit": REV})
        self.candidate = deploy.build.Release(REV, result, {}, DIGESTS)
        self.build = stack.enter_context(patch.object(deploy.build, "build_release", return_value=self.candidate))
        stack.enter_context(contextlib.redirect_stderr(io.StringIO()))

    def test_controller_lock_rejects_overlap_and_nonprivate_directory(self):
        with self.assertRaises(BlockingIOError), deploy.controller_lock(self.state):
            self.fail("two controllers must not overlap")
        self.state.chmod(0o755)
        with self.assertRaises(RuntimeError), deploy.controller_lock(self.state):
            self.fail("shared directory admitted")

    def test_first_run_pins_operator_choices_once_and_rejects_silent_rotation(self):
        self.args.identity = Path(self.profile["identity"])
        self.args.known_hosts = self.pin
        tools = {"zig": (Path("/zig"), "4" * 64), "cargo-zigbuild": (Path("/cargo-zigbuild"), "5" * 64)}
        with patch.object(deploy.build, "inspect_build_tools", return_value=tools), \
             patch.object(sys.stdin, "isatty", return_value=True), patch("builtins.input", return_value="yes") as prompt:
            self.assertEqual(APPROVE(self.args, self.profile["signer"]), self.profile)
            self.assertEqual(APPROVE(self.args, self.profile["signer"]), self.profile)
            prompt.assert_called_once()
            prompt.return_value = "no"
            with self.assertRaisesRegex(RuntimeError, "not approved"):
                APPROVE(self.args, "6"*40)
        self.assertEqual(deploy.read(self.state / "operator.json"), self.profile)

    def test_existing_host_pin_and_separate_ovh_identity_are_discovered_and_remembered(self):
        ssh = self.directory / ".ssh"
        ssh.mkdir()
        identity = ssh / "ovh_ed25519"
        identity.touch()
        (ssh / "id_ed25519").touch()
        tools = {"zig": (Path("/zig"), "4"*64), "cargo-zigbuild": (Path("/cargo-zigbuild"), "5"*64)}
        signer = "SHA256:" + "A"*43
        with patch.object(Path, "home", return_value=self.directory), \
             patch.object(deploy.build, "inspect_build_tools", return_value=tools), \
             patch.object(sys.stdin, "isatty", return_value=True), patch("builtins.input", return_value="yes"):
            profile = APPROVE(self.args, signer)
            self.assertEqual(profile["known_hosts"], str(self.pin))
            self.assertEqual(profile["identity"], str(identity))
            self.assertEqual(profile["controller_public_key"], str(ssh / "id_ed25519.pub"))
            identity.rename(self.state / "ovh_ed25519")
            with self.assertRaisesRegex(RuntimeError, "existing absolute SSH identity"):
                APPROVE(self.args, signer)

    def test_private_controller_ovh_identity_takes_precedence_on_first_use(self):
        identity = self.state / "ovh_ed25519"
        identity.touch()
        tools = {"zig": (Path("/zig"), "4"*64), "cargo-zigbuild": (Path("/cargo-zigbuild"), "5"*64)}
        with patch.object(deploy.build, "inspect_build_tools", return_value=tools), \
             patch.object(sys.stdin, "isatty", return_value=True), patch("builtins.input", return_value="yes"):
            profile = APPROVE(self.args, self.profile["signer"])
            self.assertEqual(profile["identity"], str(identity))

    def test_host_key_conflicts_and_invalid_edge_identity_stop_before_ssh(self):
        other = self.directory / "mixed"
        other.write_bytes(self.pin.read_bytes() + b"[51.161.218.175]:2222 ssh-ed25519 changed\n")
        with self.assertRaisesRegex(RuntimeError, "expected one"):
            deploy.pin_ovh(other, self.state)
        for edge in ("ubuntu", "root", "edge --unexpected"):
            with self.assertRaises(deploy.retry.RetryError):
                deploy.routes(dict(self.profile, edge_user=edge))
        self.remote.assert_not_called()

    def test_catalog8_requires_owner_transition(self):
        self.remote.return_value = {"action": "catalog8-occupied"}
        with self.assertRaisesRegex(RuntimeError, "BPNG catalog8"):
            deploy.deploy(self.args)
        self.build.assert_not_called()
        self.local.assert_not_called()

    def test_discovered_installation_builds_observes_updates_and_pins_network(self):
        phases = []
        def child(script, arguments, attempt, phase):
            phases.append(phase)
            self.assertEqual(script, "taira_update.py")
            record = deploy.read(attempt / "deployment.json")
            self.assertEqual(record["ports"], PORTS)
            self.assertIn("StrictHostKeyChecking=yes", record["guest_ssh"]["argv"])
            if phase == "observe":
                self.assertIn("--observe-installation", arguments)
                self.assertNotIn("--expected-signer", arguments)
                return
            self.assertIn("--deploy", arguments)
            self.assertEqual(arguments.count("--expected-signer"), 1)
            self.assertEqual(arguments[arguments.index("--expected-signer") + 1], self.profile["signer"])
            self.assertIn(self.candidate.result, arguments)
            self.assertIn(attempt / "observed/observation.json", arguments)
            path = attempt / "update"
            path.mkdir(mode=0o700)
            plan = dict(deployment=record, commit=REV, operation="update-" + "1" * 32)
            successor = deploy.update.successor_deployment(plan, b"plan", path)
            deploy.retry.write_public(path / "next-deployment.json", successor)
        self.local.side_effect = child
        deploy.deploy(self.args)
        self.assertEqual(phases, ["observe", "update"])
        self.build.assert_called_once()
        self.assertEqual(deploy.read(self.state / "network.json")["network_id"], NETWORK)
        self.assertFalse(deploy.read(next(self.state.glob("attempt-*/completed.json")))["fresh_genesis"])

    def test_completed_update_recovers_its_plan_from_host(self):
        plan = dict(schema="taira.daemon-update.plan.v2", deployment=installation(), commit=OLD,
                    network_id=NETWORK, artifacts=[], operation="update-"+"1"*32, units=[], retained_predecessor={},
                    guest_sha256="0"*64, runner_sha256="1"*64, capacity_sha256="2"*64, renderer_sha256=RENDERER,
                    secret_contents_read=False, transaction_submission=False, python_transaction_submission=False)
        record = deploy.installation_record({"action": "resume", "plan": plan}, deploy.routes(self.profile),
                                            self.state, NETWORK)
        self.assertEqual(record["current"]["kind"], "completed-update")
        self.assertEqual(deploy.read(Path(record["current"]["local_plan"])), plan)
        self.assertEqual(record["current"]["local_plan_sha256"], deploy.update.sha((self.state / "plan.json").read_bytes()))

    def test_fresh_uses_signed_transfer_and_native_full_completion(self):
        new_network = deploy.constants.network_id_from_genesis_hash("1"*64)
        self.remote.side_effect = [{"action": "initialize"}, dict(completed=True, commit=REV,
                                   network_id=new_network, qualification_scope="full_inrou")]
        deploy.deploy(self.args)
        path = next(self.state.glob("attempt-*/transfer-plan.json"))
        plan = deploy.read(path)
        self.assertEqual(plan["expected_commit"], plan["controller_commit"])
        self.assertEqual(plan["preparation"]["sha256"], deploy.update.sha(self.candidate.result.read_bytes()))
        self.assertEqual(self.local.call_args.args[0], "taira_release_transfer.py")
        self.assertEqual(self.remote.call_args.args[-1], DIGESTS)
        self.assertEqual(deploy.read(self.state / "network.json")["network_id"], new_network)
        self.assertTrue(deploy.read(path.parent / "completed.json")["fresh_genesis"])

    def test_no_fresh_genesis_on_prior_ledger_or_failed_probe(self):
        deploy.retry.write_public(self.state / "network.json", {"network_id": NETWORK})
        self.remote.side_effect = [RuntimeError("offline"), {"action": "initialize"}]
        for reason in ("offline", "already has"):
            with self.assertRaisesRegex(RuntimeError, reason):
                deploy.deploy(self.args)
        self.build.assert_not_called()
        self.local.assert_not_called()

    def test_failed_existing_update_never_retries_as_fresh(self):
        self.local.side_effect = [None, RuntimeError("replay mismatch")]
        with self.assertRaisesRegex(RuntimeError, "replay mismatch"):
            deploy.deploy(self.args)
        self.remote.assert_called_once()
        self.assertFalse(list(self.state.glob("attempt-*/completed.json")))
        self.assertTrue((self.state / "network.json").exists())

    def test_only_update_can_return_a_replay_decision(self):
        code = deploy.update.INCOMPATIBLE_EXIT
        with patch.object(subprocess, "run", return_value=subprocess.CompletedProcess([], code)):
            self.assertEqual(LOCAL("taira_update.py", [], self.state, "update"), code)
            for script, phase in (("taira_update.py", "observe"), ("taira_release_transfer.py", "transfer")):
                with self.subTest(phase=phase), self.assertRaisesRegex(RuntimeError, "failed"):
                    LOCAL(script, [], self.state, phase)

    def test_receipt_checks_all_rollback_paths_and_tips_and_reports_checkpoint_gaps(self):
        _, decision = incompatible_plan(installation(), "2"*64)
        deploy.retry.write_public(self.state / "deployment.json", installation())
        operation = "cutover-" + "a"*32
        for patch_row in ({"tip": dict(height=123, hash="b"*64)}, {"tip": dict(height=124, hash="f"*64)},
                          {"state": str(host.STATE / host.ROLES[-1])}, {"checkpoint_omissions": -1}):
            receipt = archive_summary(host.RUNTIME / operation)
            receipt["validators"][-1].update(patch_row)
            with self.subTest(patch_row=patch_row), self.assertRaisesRegex(RuntimeError, "incomplete BPNG"):
                deploy.record_archive(self.state, operation, decision, NEXT, receipt)
            self.assertFalse((self.state / "bpng-archive.json").exists())
        receipt = archive_summary(host.RUNTIME / operation)
        receipt["validators"][0].update(tip=dict(height=125, hash="f"*64), checkpoint_omissions=5)
        with contextlib.redirect_stderr(io.StringIO()) as err:
            deploy.record_archive(self.state, operation, decision, NEXT, receipt)
        self.assertIn("already absent", err.getvalue())
        self.assertEqual(deploy.read(self.state / "bpng-archive.json"), receipt)

    def incompatible_child(self, script, args, attempt, phase):
        if phase != "update":
            return
        output = attempt / "update"
        output.mkdir(mode=0o700)
        plan, decision = incompatible_plan(deploy.read(attempt / "deployment.json"),
                                           deploy.update.sha(self.candidate.result.read_bytes()))
        deploy.retry.write_public(output / "plan.json", plan)
        deploy.retry.write_public(output / "exit.json", {"exit_code": 0})
        deploy.retry.write_public(output / "stdout.json", decision)
        return deploy.update.INCOMPATIBLE_EXIT

    def test_incompatible_update_builds_once_and_rotates_anchor_only_after_full_reset_and_archive(self):
        def remote(route, attempt, name, function, *args):
            if name == "inspection":
                return dict(action="adopt", deployment=installation())
            self.assertEqual((name, function), ("replacement", "initialize"))
            self.assertEqual(deploy.read(self.state / "network.json")["network_id"], NETWORK)
            self.assertEqual(args[-1], deploy.read(attempt / "update/stdout.json"))
            return dict(completed=True, qualification_scope="full_inrou", commit=REV,
                        network_id=NEXT, previous_network_id=NETWORK,
                        bpng_archive=archive_summary(host.RUNTIME / args[2]))
        self.remote.side_effect = remote
        self.local.side_effect = self.incompatible_child
        deploy.deploy(self.args)
        self.build.assert_called_once()
        self.assertEqual([call.args[-1] for call in self.local.call_args_list], ["observe", "update", "transfer"])
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NEXT})
        attempt, = self.state.glob("attempt-*")
        self.assertTrue(deploy.read(attempt / "completed.json")["fresh_genesis"])
        self.assertEqual(deploy.read(attempt / "bpng-archive.json")["previous_network_id"], NETWORK)

    def test_exit_code_alone_and_stale_candidate_or_network_never_request_genesis(self):
        for field, replacement in (("reason", "timeout"), ("commit", OLD), ("network_id", NEXT),
                                   ("tips", []), ("deployment_sha256", "b"*64), ("exit_code", 255)):
            def child(*args):
                code = self.incompatible_child(*args)
                if code:
                    path = args[2] / "update" / ("exit.json" if field == "exit_code" else "stdout.json")
                    path.write_text(json.dumps(deploy.read(path) | {field: replacement}))
                return code
            self.local.side_effect = child
            self.remote.reset_mock()
            with self.subTest(field=field), self.assertRaises(RuntimeError):
                deploy.deploy(self.args)
            self.remote.assert_called_once()
            self.assertEqual(deploy.read(self.state / "network.json")["network_id"], NETWORK)
        self.assertFalse(list(self.state.glob("attempt-*/completed.json")))

    def test_failed_replacement_never_reports_a_new_network_or_an_archive(self):
        self.local.side_effect = self.incompatible_child
        for outcome in (RuntimeError("native preflight failed"), dict(completed=True, commit=REV,
                        qualification_scope="full_inrou", network_id=NEXT, previous_network_id=NETWORK,
                        bpng_archive={"status": "unverified"})):
            self.remote.side_effect = [self.remote.return_value, outcome]
            with self.assertRaises(RuntimeError):
                deploy.deploy(self.args)
            self.assertEqual(deploy.read(self.state / "network.json")["network_id"], NETWORK)
        self.assertFalse(list(self.state.glob("attempt-*/completed.json")))
        self.assertFalse(list(self.state.glob("attempt-*/bpng-archive.json")))

    def test_rejects_unconfirmed_or_reduced_fresh_result(self):
        self.remote.side_effect = [{"action": "initialize"}, dict(completed=True, commit=REV,
                                   network_id=NETWORK, qualification_scope="core_testnet")]
        with self.assertRaisesRegex(RuntimeError, "did not complete"):
            deploy.deploy(self.args)
        self.assertFalse((self.state / "network.json").exists())

    def test_same_release_proves_readiness_and_all_binary_digests_without_restart(self):
        self.head.return_value = (OLD, self.profile["signer"])
        self.build.return_value = deploy.build.Release(OLD, self.candidate.result, {}, DIGESTS)
        self.remote.side_effect = [self.remote.return_value, dict(commit=OLD, network_id=NETWORK, verified=True)]
        deploy.deploy(self.args)
        self.assertEqual(self.remote.call_args.args[3], "verify_running")
        self.assertEqual(self.remote.call_args.args[-1], DIGESTS)
        self.local.assert_not_called()

    def test_dry_run_requires_no_host_keys_build_or_ssh(self):
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream), patch.object(sys, "argv", ["deploy", "--plan-only"]):
            deploy.main()
        for name in DIGESTS:
            self.assertIn(name, stream.getvalue())
        command = deploy.release.build_command(deploy.ROOT, deploy.ROOT / "target", "cargo", deploy.release.TARGET)
        for feature in command[command.index("--features") + 1].split(","):
            self.assertIn(feature, stream.getvalue())
        self.local.assert_not_called()
        self.remote.assert_not_called()
        self.build.assert_not_called()

    def test_remote_payload_runs_with_an_isolated_interpreter(self):
        # Exercise the exact transport and imports, substituting only a harmless
        # read-only function for the host's actual systemd inspection.
        original = deploy.retry.public_record
        def source(path, *args, **kwargs):
            raw = original(path, *args, **kwargs)
            if path == SCRIPTS / "taira_deploy_host.py":
                raw += b'\ndef inspect_host(*args): return {"values": list(args)}\n'
            return raw
        with patch.object(deploy.retry, "validate_ovh_guest", return_value=[sys.executable, "-I", "-"]), \
             patch.object(deploy.retry, "public_record", side_effect=source):
            self.assertEqual(REMOTE({"guest_ssh": {}}, self.state, "probe", "inspect_host", NETWORK, PORTS),
                             {"values": [NETWORK, PORTS]})

    def test_signed_file_review_refuses_missing_or_modified_source(self):
        with patch.object(deploy.release, "commit_entries", return_value=b""):
            with self.assertRaisesRegex(RuntimeError, "complete deployment"):
                SIGNED(REV)
        rows = []
        for name in deploy.CONTROLLERS:
            path = SCRIPTS / name
            blob = path.read_bytes()
            digest = hashlib.sha1(f"blob {len(blob)}\0".encode() + blob).hexdigest()
            rows.append(f"{'100755' if os.access(path, os.X_OK) else '100644'} {digest} 0\tscripts/{name}".encode())
        with patch.object(deploy.release, "commit_entries", side_effect=lambda *_: b"\0".join(rows)), \
             patch.object(deploy.release, "git", return_value=b""):
            SIGNED(REV)
            rows[0] = rows[0].replace(rows[0].split()[1], b"0"*40)
            with self.assertRaises(RuntimeError):
                SIGNED(REV)


APPROVE = deploy.approve_settings
SIGNED = deploy.signed_sources
REMOTE = deploy.remote
LOCAL = deploy.local


class Host(unittest.TestCase):
    """Use real generated unit syntax and private temporary service/ledger paths."""

    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        for key in ("RUNTIME", "STATE", "CONFIG", "UNITS"):
            path = self.root / key
            path.mkdir(mode=0o700)
            stack.enter_context(patch.object(host, key, path))
        (host.RUNTIME / "authority").mkdir(mode=0o700)
        for role in host.ROLES:
            (host.STATE / role).mkdir(mode=0o700)
            (host.CONFIG / role).mkdir()
            guard = host.STATE / ".public-reset-control-v1" / role
            guard.mkdir(parents=True)
            (guard / "guard.json").write_text("{}")
        self.locks = stack.enter_context(patch.object(host.guest, "deployment_locks", return_value=contextlib.nullcontext()))
        self.command = stack.enter_context(patch.object(host.guest, "command", return_value=b"not-found\n"))
        self.digest = stack.enter_context(patch.object(host.guest, "native_digest", side_effect=lambda p: DIGESTS[p.name]))
        self.identity = stack.enter_context(patch.object(host.guest, "public_identity", return_value={"height":120}))
        def stamp(path, directory=False):
            info = Path(path).lstat()
            return [info.st_dev, info.st_ino, info.st_mode, 0, 0, info.st_nlink,
                    info.st_size, info.st_mtime_ns, info.st_ctime_ns]
        stack.enter_context(patch.object(host.guest, "stamp", side_effect=stamp))
        for name in ("ROLES", "PORTS", "NETWORK"):
            stack.enter_context(patch.object(host.guest, name, None, create=True))

    def install(self, update=False):
        network = host.RUNTIME / "run/network"
        network.mkdir(mode=0o700, parents=True)
        (network / "genesis.json").write_text("{}")
        for i, role in enumerate(host.ROLES):
            release = host.CONFIG / role / "releases" / OLD
            (release / "bin").mkdir(parents=True)
            (release / "bin/iroha3d_taira").write_bytes(b"exe")
            (host.CONFIG / role / "current").symlink_to(release)
            journal = host.STATE / role / host.JOURNALS[0]
            journal.parent.mkdir(parents=True)
            journal.touch()
            unit = units.render(role, str(network / f"runtime/taira-runtime-signers/peer{i}.private_key"),
                                config_file="beacon.toml").replace("/srv/taira", str(host.CONFIG))
            if update:
                unit = unit.replace(f"{host.CONFIG}/{role}/current/bin/iroha3d_taira",
                                    f"{host.RUNTIME}/release-{REV}-update-{'1'*32}/bin/iroha3d_taira")
            host.unit_path(role).write_text(unit)

    def inspect(self, commit=OLD):
        return host.inspect_host(NETWORK, PORTS, RENDERER, commit)

    def test_adoption_uses_native_checkpoint_floor_even_when_tip_is_newer(self):
        self.install()
        def events(height):
            return [dict(message=f"Successfully created a snapshot of state at_height={height}", time_us=10)]
        with patch.object(host.guest, "systemd", return_value={"InvocationID": "a"*32}), \
             patch.object(host.guest, "snapshot_events", side_effect=[events(h) for h in (120, 117, 119, 118)] + [[]]):
            self.assertEqual(self.inspect(REV)["deployment"]["replay_floor"], 117)
            with self.assertRaisesRegex(RuntimeError, "no native positive-height"):
                self.inspect(REV)

    def test_catalog8_cannot_be_confused_with_an_empty_host(self):
        unit = host.UNITS / "taira-public-catalog8-validator-3.service"
        unit.touch()
        self.assertEqual(self.inspect(), {"action": "catalog8-occupied"})
        self.locks.assert_not_called()
        with self.assertRaisesRegex(RuntimeError, "occupies Taira"):
            host.vacant()
        unit.unlink()
        self.command.return_value = b"loaded\n"
        with self.assertRaisesRegex(RuntimeError, "catalog8"):
            self.inspect()

    def test_only_positive_vacancy_allows_fresh(self):
        self.assertEqual(self.inspect(), {"action": "initialize"})
        self.assertEqual(self.command.call_count, 8)
        self.command.return_value = b"loaded\n"
        with self.assertRaisesRegex(RuntimeError, "systemd"):
            self.inspect()
        self.command.return_value = b"not-found\n"
        for path in (host.STATE / host.ROLES[0] / "snapshot", host.unit_path(host.ROLES[1]),
                     host.CONFIG / host.ROLES[2] / "current"):
            path.symlink_to(self.root / "absent")
            with self.assertRaises((RuntimeError, OSError)):
                self.inspect()
            path.unlink()
        (host.RUNTIME / "authority").rmdir()
        with self.assertRaises(FileNotFoundError):
            self.inspect()

    def test_native_service_adoption_reads_public_bindings_only(self):
        self.install()
        record = self.inspect()["deployment"]
        self.assertEqual(record["config_filename"], "beacon.toml")
        self.assertEqual(record["current"]["commit"], OLD)
        self.assertEqual(record["genesis_manifest"], str(host.RUNTIME / "run/network/genesis.json"))
        self.assertEqual(record["ports"], PORTS)
        self.assertEqual(record["replay_floor"], 120)
        self.assertEqual(self.identity.call_count, 4)
        self.assertEqual(self.digest.call_count, 4)
        self.identity.side_effect = RuntimeError("stale network")
        with self.assertRaisesRegex(RuntimeError, "stale network"):
            self.inspect()
        self.command.assert_not_called()

    def test_recovery_requires_matching_successful_prior_update(self):
        self.install(update=True)
        name = "update-"+"1"*32
        directory = host.RUNTIME / name
        directory.mkdir(mode=0o700)
        plan = dict(commit=REV, network_id=NETWORK, operation=name, deployment=installation())
        deploy.retry.write_public(directory/"intent.json", plan)
        with self.assertRaises(FileNotFoundError):
            self.inspect()
        done = dict(commit=REV, network_id=NETWORK, state_preserved=True, runtime_update_complete=True)
        deploy.retry.write_public(directory/"result.json", done)
        self.assertEqual(self.inspect(), {"action": "resume", "plan": plan})
        (directory/"result.json").write_text(json.dumps(dict(done, state_preserved=False)))
        with self.assertRaisesRegex(RuntimeError, "completed update"):
            self.inspect()

    def test_same_revision_still_checks_helpers_and_each_live_daemon(self):
        self.install()
        reader = os.readlink
        def readlink(path, *args, **kwargs):
            if str(path).startswith("/proc/"):
                i = int(path.split("/")[2]) - 1
                return str(host.CONFIG / host.ROLES[i] / "releases" / OLD / "bin/iroha3d_taira")
            return reader(path, *args, **kwargs)
        def state(unit):
            return {"MainPID":unit[-9], "SubState":"running", "ActiveState":"active"}
        with patch.object(host.os, "readlink", side_effect=readlink), \
             patch.object(host.guest, "public_probe", return_value=b"Ready") as probe, \
             patch.object(host.guest, "systemd", side_effect=state):
            self.assertTrue(host.verify_running(NETWORK, PORTS, RENDERER, OLD, DIGESTS)["verified"])
            self.assertEqual(probe.call_count, 4)
            with self.assertRaisesRegex(RuntimeError, "installed attachment_sanitizer"):
                host.verify_running(NETWORK, PORTS, RENDERER, OLD, dict(DIGESTS, attachment_sanitizer="0"*64))

    def test_fresh_requires_exact_verified_import_before_running_kagami(self):
        operation = "cutover-"+"1"*32
        directory = host.RUNTIME / f"release-import-{REV}-{'2'*64}"
        directory.mkdir(mode=0o700)
        (directory / "completed.json").write_text("{}")
        with patch.object(host.guest, "require_ovh_host"):
            with self.assertRaisesRegex(RuntimeError, "incomplete"):
                host.initialize(REV, "2"*64, operation, {})
            with self.assertRaisesRegex(RuntimeError, "changed"):
                host.initialize(REV, "2"*64, operation, dict(DIGESTS, iroha="0"*64))
        self.assertFalse((host.RUNTIME / operation).exists())

    def test_existing_ledger_requires_matching_untouched_prestop_evidence(self):
        plan, decision = incompatible_plan(installation(), "2"*64)
        directory = host.RUNTIME / plan["operation"]
        directory.mkdir(mode=0o700)
        deploy.retry.write_public(directory / "intent.json", plan)
        deploy.retry.write_public(directory / "incompatible.json", decision)
        rows = [dict(role=role, state_root_identity=[1, i], current_target="old", config_stamp=[4], unit_stamp=[5])
                for i, role in enumerate(host.ROLES)]
        deploy.retry.write_public(directory / "retained-entry.json", rows)
        with patch.object(host.guest, "configure"), patch.object(host.guest, "retained_identity", side_effect=rows), \
             patch.object(host.guest, "verify_stopped_cohort_prefixes") as verify:
            self.assertEqual(host.incompatible_installation(REV, "2"*64, DIGESTS, decision), plan["deployment"])
            verify.assert_called_once_with(decision["tips"])
            with self.assertRaisesRegex(RuntimeError, "selected Taira release"):
                host.incompatible_installation(REV, "3"*64, DIGESTS, decision)
            with self.assertRaisesRegex(RuntimeError, "selected Taira release"):
                host.incompatible_installation(REV, "2"*64, dict(DIGESTS, iroha="f"*64), decision)
            (directory / "stop-intent.json").touch()
            with self.assertRaisesRegex(RuntimeError, "conflicting"):
                host.incompatible_installation(REV, "2"*64, DIGESTS, decision)

    def test_replacement_checks_history_before_native_apply_then_verifies_the_parked_ledger(self):
        import taira_deploy_genesis as generator
        import taira_deploy_history as history
        import taira_deploy_reset as reset

        operation = "cutover-" + "4"*32
        directory = host.RUNTIME / f"release-import-{REV}-{'2'*64}"
        (directory / "source/source").mkdir(parents=True)
        (directory / "completed.json").write_text("{}")
        deployment = installation()
        _, decision = incompatible_plan(deployment, "2"*64)
        events = []
        def start(*args, **kwargs):
            self.assertEqual(kwargs, dict(apply=True, deployment=deployment))
            events.append("apply")
            return dict(completed=True, commit=REV, network_id=NEXT, previous_network_id=NETWORK,
                        qualification_scope="full_inrou")
        output = host.RUNTIME / operation
        self.command.side_effect = [REV.encode(), b""]
        with patch.object(host.guest, "require_ovh_host"), patch.object(sys, "path", sys.path.copy()), \
             contextlib.chdir(self.root), patch.object(host.subprocess, "run"), \
             patch.object(host, "incompatible_installation", return_value=deployment), \
             patch.object(reset, "check_vacant") as vacant, patch.object(reset, "check_occupied") as occupied, \
             patch.object(generator, "prepare_genesis", return_value={"network_id": NEXT}), \
             patch.object(history, "capture", side_effect=lambda *a: events.append("capture") or {"old": True}), \
             patch.object(reset, "deploy_reset", side_effect=start), \
             patch.object(history, "verify_archive", side_effect=lambda *a: events.append("verify") or archive_summary(output)) as verify:
            report = host.initialize(REV, "2"*64, operation, DIGESTS, decision)
            occupied.assert_called_once_with(host.RUNTIME / "authority", deployment)
            vacant.assert_not_called()
            verify.assert_called_once_with(output, {"old": True}, NEXT)
        self.assertEqual(events, ["capture", "apply", "verify"])
        self.assertEqual(report["bpng_archive"], archive_summary(output))

    def test_fresh_uses_the_verified_import_and_returns_only_the_native_outcome(self):
        import taira_deploy_genesis as generator
        import taira_deploy_reset as reset

        operation = "cutover-" + "1" * 32
        directory = host.RUNTIME / f"release-import-{REV}-{'2'*64}"
        source = directory / "source/source"
        source.mkdir(mode=0o700, parents=True)
        (directory / "completed.json").write_text("{}")
        bins = directory / "artifacts/bin"
        output = host.RUNTIME / operation
        manifest = output / "source-manifest.json"
        public = dict(completed=True, commit=REV, network_id=NETWORK, qualification_scope="full_inrou")
        genesis = dict(network_id=NETWORK)
        self.command.side_effect = [REV.encode() + b"\n", b""] + [b"not-found\n"] * 8
        with patch.object(host.guest, "require_ovh_host"), patch.object(sys, "path", sys.path.copy()), \
             contextlib.chdir(self.root), patch.object(reset, "check_vacant") as check, \
             patch.object(host.subprocess, "run") as run, \
             patch.object(generator, "prepare_genesis", return_value=genesis) as prepare, \
             patch.object(reset, "deploy_reset", return_value=dict(public, inventory="private")) as apply:
            self.assertEqual(host.initialize(REV, "2"*64, operation, DIGESTS), public)
            self.assertEqual(Path.cwd(), source)
            self.assertEqual(sys.path[0], str(source / "scripts"))
        check.assert_called_once_with(host.RUNTIME / "authority")
        self.assertEqual(run.call_args.args[0], [
            bins / "iroha", "taira", "public-reset", "source-manifest", "--source-root", source])
        self.assertEqual(run.call_args.kwargs["stdout"].name, str(manifest))
        prepare.assert_called_once_with(output, bins, REV, Path("/private/runtime/taira-inrou-canary"), manifest)
        apply.assert_called_once_with(output, bins, REV, genesis, manifest, host.RUNTIME / "authority", apply=True)


if __name__ == "__main__":
    unittest.main()
