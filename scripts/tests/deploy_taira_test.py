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
PROOF = dict(commit=OLD, receipt_sha256="c"*64, network_id=NETWORK)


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
        self.remote.return_value = {"action": "adopt", "deployment": installation(), "commissioning": PROOF}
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
        self.args.base_api_port = 8080
        self.args.edge_user = "taira"
        tools = {"zig": (Path("/zig"), "4" * 64), "cargo-zigbuild": (Path("/cargo-zigbuild"), "5" * 64)}
        with patch.object(deploy.build, "inspect_build_tools", return_value=tools), \
             patch.object(sys.stdin, "isatty", return_value=True), patch("builtins.input", return_value="yes") as prompt:
            self.assertEqual(APPROVE(self.args, self.profile["signer"]), self.profile)
            self.args.base_api_port = None
            self.args.edge_user = None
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
            self.assertEqual(profile["base_port"], 28880)
            self.assertEqual(profile["edge_user"], "taira-edge")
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

    def test_lost_pin_recovered_only_from_matching_completion_and_reused_for_verification(self):
        observed = dict(action="adopt", deployment=dict(installation(), network_id=NEXT),
                        commissioning=dict(PROOF, network_id=NEXT))
        self.head.return_value = (OLD, self.profile["signer"])
        self.build.return_value = deploy.build.Release(OLD, self.candidate.result, {}, DIGESTS)
        self.remote.side_effect = [observed, dict(commit=OLD, network_id=NEXT, verified=True)]
        deploy.deploy(self.args)
        self.assertEqual([call.args[4] for call in self.remote.call_args_list], [None, NEXT])
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NEXT})
        self.local.assert_not_called()

    def test_missing_or_mismatched_proof_never_pins_an_advertised_network(self):
        for proof in ({}, dict(PROOF, network_id=NEXT), dict(PROOF, commit=REV), dict(PROOF, receipt_sha256="")):
            self.remote.return_value = dict(action="adopt", deployment=installation(), commissioning=proof)
            with self.subTest(proof=proof), self.assertRaises(RuntimeError):
                deploy.deploy(self.args)
            self.assertFalse((self.state / "network.json").exists())
        deploy.retry.write_public(self.state / "network.json", {"network_id": NEXT})
        self.remote.return_value = dict(action="adopt", deployment=installation(), commissioning=PROOF)
        with self.assertRaisesRegex(RuntimeError, "network or installation root changed"):
            deploy.deploy(self.args)
        self.assertEqual(self.remote.call_args.args[4], NEXT)
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NEXT})
        self.build.assert_not_called()

    def test_fresh_uses_signed_transfer_and_native_full_completion(self):
        self.profile["base_port"] = 28880
        new_network = deploy.constants.network_id_from_genesis_hash("1"*64)
        self.remote.side_effect = [{"action": "initialize"}, dict(completed=True, commit=REV,
                                   network_id=new_network, qualification_scope="full_inrou")]
        deploy.deploy(self.args)
        path = next(self.state.glob("attempt-*/transfer-plan.json"))
        plan = deploy.read(path)
        self.assertEqual(plan["expected_commit"], plan["controller_commit"])
        self.assertEqual(plan["preparation"]["sha256"], deploy.update.sha(self.candidate.result.read_bytes()))
        self.assertEqual(self.local.call_args.args[0], "taira_release_transfer.py")
        self.assertEqual(self.remote.call_args_list[0].args[5], [28880, 28881, 28882, 28883])
        self.assertEqual(self.remote.call_args.args[-3:], (DIGESTS, None, 28880))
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

    def test_preserve_ledger_rejects_vacancy_before_build_or_transfer(self):
        self.args.preserve_ledger = True
        self.remote.return_value = {"action": "initialize"}
        with self.assertRaisesRegex(RuntimeError, "--preserve-ledger requires an existing"):
            deploy.deploy(self.args)
        self.remote.assert_called_once()
        self.build.assert_not_called()
        self.local.assert_not_called()
        self.assertFalse((self.state / "network.json").exists())

    def test_preserve_ledger_refuses_confirmed_incompatibility_before_replacement(self):
        self.args.preserve_ledger = True
        self.local.side_effect = self.incompatible_child
        deploy.retry.write_public(self.state / "network.json", {"network_id": NETWORK})
        with self.assertRaisesRegex(RuntimeError, "Incompatible occupied Taira history"):
            deploy.deploy(self.args)
        self.remote.assert_called_once()
        self.assertEqual([call.args[-1] for call in self.local.call_args_list], ["observe", "update"])
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NETWORK})
        self.assertFalse(list(self.state.glob("attempt-*/completed.json")))

    def test_preserve_ledger_plan_describes_update_only(self):
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream), patch.object(sys, "argv", ["deploy", "--plan-only", "--preserve-ledger"]):
            deploy.main()
        self.assertIn("same ledger only", stream.getvalue())
        self.assertIn("Never generate genesis", stream.getvalue())
        self.remote.assert_not_called()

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

    def test_incompatible_update_stops_before_transfer_and_preserves_the_anchor(self):
        self.local.side_effect = self.incompatible_child
        with self.assertRaisesRegex(RuntimeError, "certified full-State genesis"):
            deploy.deploy(self.args)
        self.build.assert_called_once()
        self.assertEqual([call.args[-1] for call in self.local.call_args_list], ["observe", "update"])
        self.remote.assert_called_once()
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NETWORK})
        attempt, = self.state.glob("attempt-*")
        self.assertFalse((attempt / "completed.json").exists())
        self.assertFalse((attempt / "bpng-archive.json").exists())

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

    def test_first_install_rejects_replacement_receipts_before_pinning_a_network(self):
        result = dict(completed=True, commit=REV, qualification_scope="full_inrou", network_id=NEXT)
        for extra in (dict(previous_network_id=NETWORK), dict(bpng_archive={"status": "archived"})):
            self.remote.side_effect = [{"action": "initialize"}, result | extra]
            with self.subTest(extra=extra), self.assertRaisesRegex(RuntimeError, "did not complete"):
                deploy.deploy(self.args)
            self.assertEqual(self.remote.call_args.args[3], "initialize")
            self.assertFalse((self.state / "network.json").exists())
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

    def test_make_preserve_ledger_arguments_never_fall_back_on_a_typo(self):
        make = (SCRIPTS.parent / "Makefile").read_text().split(".PHONY: deploy-taira\n", 1)[1].split("\n\n", 1)[0]
        (self.state / "Makefile").write_text(make + "\n")
        script = self.state / "scripts/deploy_taira.py"
        script.parent.mkdir()
        script.write_text("import sys; print(repr(sys.argv[1:]))\n")
        for value, expected in (("", []), ("1", ["--preserve-ledger"]), ("yes", None)):
            child = subprocess.run(["make", "deploy-taira", "TAIRA_PRESERVE_LEDGER=" + value],
                                   cwd=self.state, text=True, capture_output=True,
                                   env={"PATH": os.environ["PATH"]})
            if expected is None:
                self.assertNotEqual(child.returncode, 0)
                self.assertEqual(child.stdout, "")
            else:
                self.assertEqual(child.returncode, 0, child.stderr)
                self.assertEqual(child.stdout.strip(), repr(expected))

    def test_remote_payload_runs_with_an_isolated_interpreter(self):
        # Exercise the exact transport and imports, substituting only a harmless
        # read-only function for the host's actual systemd inspection.
        original = deploy.retry.public_record
        def source(path, *args, **kwargs):
            raw = original(path, *args, **kwargs)
            if path == SCRIPTS / "taira_deploy_host.py":
                raw += (b'\ndef inspect_host(*args):\n'
                        b'    if args[0] == "pending":\n'
                        b'        raise guest.PendingReset("private details")\n'
                        b'    if args[0] is None:\n'
                        b'        from taira_retry import completed_attempt\n'
                        b'        from taira_constants import canonical_network_id\n'
                        b'    return {"values": list(args)}\n')
            return raw
        with patch.object(deploy.retry, "validate_ovh_guest", return_value=[sys.executable, "-I", "-"]), \
             patch.object(deploy.retry, "public_record", side_effect=source):
            self.assertEqual(REMOTE({"guest_ssh": {}}, self.state, "probe", "inspect_host", NETWORK, PORTS),
                             {"values": [NETWORK, PORTS]})
            self.assertEqual(REMOTE({"guest_ssh": {}}, self.state, "unpinned", "inspect_host", None, PORTS),
                             {"values": [None, PORTS]})
            with self.assertRaisesRegex(RuntimeError, "unfinished signed reset") as error:
                REMOTE({"guest_ssh": {}}, self.state, "pending", "inspect_host", "pending", PORTS)
            self.assertNotIn("private details", str(error.exception))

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
        listener = stack.enter_context(patch.object(host.socket, "socket"))
        self.bind = listener.return_value.__enter__.return_value.bind
        def stamp(path, directory=False):
            info = Path(path).lstat()
            return [info.st_dev, info.st_ino, info.st_mode, 0, 0, info.st_nlink,
                    info.st_size, info.st_mtime_ns, info.st_ctime_ns]
        stack.enter_context(patch.object(host.guest, "stamp", side_effect=stamp))
        for name in ("ROLES", "PORTS", "NETWORK", "STATE_ROOT", "KURA_HASH_JOURNAL"):
            stack.enter_context(patch.object(host.guest, name, None, create=True))

    def install(self, update=False, attempt="run"):
        network = host.RUNTIME / attempt / "network"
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

    def commission(self, *, updated=False):
        """Build root-equivalent evidence and exercise the real completion verifier offline."""
        attempt = host.RUNTIME / ("cutover-" + "4"*32)
        self.install(attempt=attempt.name)
        attempt.chmod(0o700)
        journal = host.RUNTIME / "journal-v1"
        for path in (attempt / "assembly", attempt / "native/preflight",
                     journal / "completed", journal / "deployment-proven"):
            path.mkdir(mode=0o700, parents=True)
        journal.chmod(0o700)
        read = deploy.retry.public_record
        def public(path, *args, **kwargs):
            self.assertEqual(kwargs.pop("owner"), 0)
            return read(path, *args, owner=os.getuid(), **kwargs)
        self.enterContext(patch.object(deploy.retry, "public_record", side_effect=public))
        self.digest.side_effect = lambda p: (DIGESTS[p.name] if p.name == "iroha3d_taira"
                                              else hashlib.sha256(p.read_bytes()).hexdigest())
        self.genesis = self.enterContext(patch.object(host.guest, "native_kura_hash", return_value="1"*64))
        self.probe = self.enterContext(patch.object(host.guest, "public_probe"))
        self.enterContext(patch.object(host.guest, "systemd", side_effect=lambda unit: dict(
            MainPID=unit[-9], ActiveState="active", SubState="running", ControlPID="0")))
        nonce = "2"*32
        deployment_id = f"taira-public-{OLD[:8]}-{nonce}"
        validators, clients, finals = [], [], []
        for i, role in enumerate(host.ROLES):
            release = host.CONFIG / role / "releases" / OLD
            (release / "genesis").mkdir()
            (release / "genesis/genesis.json").write_bytes(b"signed block")
            (release / "genesis/genesis.sha256").write_text("1"*64 + "\n")
            artifacts = []
            for name, path in (("iroha3d", release / "bin/iroha3d_taira"),
                               ("genesis", release / "genesis/genesis.json"),
                               ("genesis_hash", release / "genesis/genesis.sha256")):
                artifacts.append(dict(role=name, remote_path=str(path), sha256=self.digest(path),
                                      size=path.stat().st_size, source_commit=OLD))
            unit = host.unit_path(role)
            finals.append(dict(validator=role, sha256=hashlib.sha256(unit.read_bytes()).hexdigest()))
            validators.append(dict(slug=role, systemd_unit=unit.name, service_root=str(host.CONFIG / role),
                                   state_root=str(host.STATE / role), artifacts=artifacts))
            clients.append(dict(slug=role, probe_origin=f"http://127.0.0.1:{PORTS[i]}/"))
        inventory = dict(schema="iroha.taira.public-reset.executor-inventory.v1", qualification_scope="full_inrou",
                         chain_id=deploy.constants.CHAIN_ID, chain_discriminant=369, next_genesis_hash="1"*64,
                         deployment_id=deployment_id, revision=dict(commit=OLD), authorization_nonce=nonce,
                         inrou_stage_tree_sha256="3"*64, inrou_canary=dict(stage_tree_sha256="3"*64),
                         operator_public_key="ed0120" + "A"*64, validators=validators, validator_clients=clients,
                         beacon_bootstrap=dict(genesis_manifest=list(b"{}"), final_units=finals))
        (attempt / "network/genesis.expected_hash").write_text(NEXT + "\n")
        write = deploy.retry.write_public
        digest = write(attempt / "assembly/inventory.json", inventory)
        write(attempt / "assembly/authorization.json", {"owner": "signed"})
        write(attempt / "native/preflight/stdout", dict(schema="iroha.taira.public-reset.report.v1",
              command="preflight", status="ok", qualification_scope="full_inrou", deployment_id=deployment_id,
              revision=OLD, inventory_sha256=digest, authorization_sha256="f"*64))
        write(attempt / "apply-started.json", deploy.retry.preflight_identity(attempt, inventory))
        receipt = dict(schema="iroha.taira.public-reset.journal.v1", deployment_id=deployment_id,
                       qualification_scope="full_inrou", inventory_sha256=digest, authorization_sha256="f"*64,
                       authorization_nonce=nonce, status="completed", phase="completed", next_step=14,
                       recovery_intent=None, touched_validators=list(host.ROLES), edge_touched=True,
                       edge_rollback_complete=False, rollback_next_validator=0, failure_summary="", rollback_failures=[])
        self.terminal = journal / "completed" / ("f"*64 + ".json")
        self.proven = journal / "deployment-proven" / self.terminal.name
        self.receipt = write(self.terminal, receipt)
        write(self.proven, dict(receipt, status="sealing", phase="seal", next_step=12))
        if updated:
            record = dict(installation(), network_id=NEXT, genesis_manifest=str(attempt / "network/genesis.json"))
            plan, _ = incompatible_plan(record, "6"*64)
            plan["network_id"] = NEXT
            retained = host.RUNTIME / plan["operation"]
            retained.mkdir(mode=0o700)
            daemon = host.RUNTIME / f"release-{REV}-{plan['operation']}/bin/iroha3d_taira"
            for role, row in zip(host.ROLES, plan["units"], strict=True):
                unit = host.unit_path(role)
                unit.write_text(unit.read_text().replace(str(host.CONFIG / role / "current/bin/iroha3d_taira"),
                                                       str(daemon)))
                row["after_sha256"] = hashlib.sha256(unit.read_bytes()).hexdigest()
            write(retained / "intent.json", plan)
            write(retained / "result.json", dict(commit=REV, network_id=NEXT, state_preserved=True,
                                                  runtime_update_complete=True))
        reader = os.readlink
        def readlink(path, *args, **kwargs):
            if str(path).startswith("/proc/"):
                role = host.ROLES[int(path.split("/")[2]) - 1]
                return str(daemon if updated else host.CONFIG / role / "releases" / OLD / "bin/iroha3d_taira")
            return reader(path, *args, **kwargs)
        self.enterContext(patch.object(host.os, "readlink", side_effect=readlink))
        return attempt

    def test_unpinned_completed_cutover_recovers_network_even_beside_catalog8(self):
        self.commission()
        (host.UNITS / host.CATALOG_UNITS[0]).touch()
        row = host.inspect_host(None, PORTS, RENDERER, OLD)
        self.assertEqual(row["commissioning"], dict(PROOF, receipt_sha256=self.receipt, network_id=NEXT))
        self.assertEqual(row["deployment"]["network_id"], NEXT)
        self.assertEqual(host.guest.NETWORK, NEXT)
        self.assertEqual((self.genesis.call_count, self.identity.call_count, self.probe.call_count), (4, 4, 4))
        self.locks.assert_called_once()

    def test_unpinned_completed_update_requires_its_original_commissioning(self):
        self.commission(updated=True)
        row = host.inspect_host(None, PORTS, RENDERER, REV)
        self.assertEqual(row["action"], "resume")
        self.assertEqual(row["commissioning"], dict(PROOF, receipt_sha256=self.receipt, network_id=NEXT))
        self.identity.assert_called_with(3, expected_commit=REV)
        self.proven.unlink()
        with self.assertRaises(FileNotFoundError):
            host.inspect_host(None, PORTS, RENDERER, REV)

    def test_recovery_rejects_pending_conflicting_and_missing_native_receipts(self):
        self.commission()
        pending = host.RUNTIME / "journal-v1/other.journal.json"
        pending.touch()
        with self.assertRaisesRegex(RuntimeError, "pending native"):
            host.inspect_host(None, PORTS, RENDERER, OLD)
        pending.unlink()
        conflict = self.terminal.with_name("a"*64 + ".json")
        deploy.retry.write_public_bytes(conflict, self.terminal.read_bytes())
        with self.assertRaisesRegex(RuntimeError, "ambiguous"):
            host.inspect_host(None, PORTS, RENDERER, OLD)
        conflict.unlink()
        self.terminal.unlink()
        with self.assertRaisesRegex(RuntimeError, "completed receipt is missing"):
            host.inspect_host(None, PORTS, RENDERER, OLD)
        self.identity.assert_not_called()

    def test_recovery_rejects_unrelated_inventory_and_changed_genesis_or_live_network(self):
        attempt = self.commission()
        with self.assertRaisesRegex(RuntimeError, "commissioning inventory"):
            host.inspect_host(None, host.api_ports(28880), RENDERER, OLD)
        for path in (attempt / "network/genesis.json", attempt / "network/genesis.expected_hash",
                     host.CONFIG / host.ROLES[0] / "releases" / OLD / "genesis/genesis.json",
                     host.unit_path(host.ROLES[0]), attempt / "assembly/inventory.json"):
            original = path.read_bytes()
            path.write_bytes(original + b"\n")
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                host.inspect_host(None, PORTS, RENDERER, OLD)
            path.write_bytes(original)
        self.genesis.return_value = "3"*64
        with self.assertRaisesRegex(RuntimeError, "retained genesis"):
            host.inspect_host(None, PORTS, RENDERER, OLD)
        self.genesis.return_value = "1"*64
        self.identity.side_effect = RuntimeError("foreign live network")
        with self.assertRaisesRegex(RuntimeError, "foreign live"):
            host.inspect_host(None, PORTS, RENDERER, OLD)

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

    def test_catalog8_allows_only_a_complete_verified_native_installation(self):
        self.install()
        for name in host.CATALOG_UNITS:
            (host.UNITS / name).touch()
        ports = host.api_ports(host.OVH_BASE_PORT)
        observed = host.inspect_host(NEXT, ports, RENDERER, OLD)
        self.assertEqual(observed["action"], "adopt")
        self.assertEqual(observed["deployment"]["network_id"], NEXT)
        self.assertEqual(host.guest.PORTS, tuple(ports))
        self.assertEqual(self.identity.call_count, len(host.ROLES))
        self.locks.assert_called_once()
        self.identity.side_effect = RuntimeError("stale network")
        with self.assertRaisesRegex(RuntimeError, "stale network"):
            host.inspect_host(NEXT, ports, RENDERER, OLD)
        (host.CONFIG / host.ROLES[-1] / "current").unlink()
        self.assertEqual(self.inspect(), {"action": "catalog8-occupied"})
        self.bind.assert_not_called()

    def test_catalog8_rechecked_under_lock_after_native_selectors_disappear(self):
        for role in host.ROLES:
            (host.CONFIG / role / "current").symlink_to(self.root / "absent")
        (host.UNITS / host.CATALOG_UNITS[0]).touch()

        @contextlib.contextmanager
        def lock(request):
            for role in host.ROLES:
                (host.CONFIG / role / "current").unlink()
            yield

        self.locks.side_effect = lock
        with self.assertRaisesRegex(RuntimeError, "occupies Taira"):
            self.inspect()
        self.bind.assert_not_called()

    def test_catalog8_blocks_replacement_even_with_existing_native_selectors(self):
        self.install()
        _, decision = incompatible_plan(installation(), "2"*64)
        unit = host.UNITS / host.CATALOG_UNITS[0]
        unit.touch()
        with self.assertRaisesRegex(RuntimeError, "occupies Taira"):
            host.incompatible_installation(REV, "2"*64, DIGESTS, decision)
        self.locks.assert_called_once()
        unit.unlink()
        self.command.return_value = b"loaded\n"
        with self.assertRaisesRegex(RuntimeError, "catalog8"):
            host.incompatible_installation(REV, "2"*64, DIGESTS, decision)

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

    def test_api_ports_require_four_valid_tcp_ports(self):
        self.assertEqual(host.api_ports(1), [1, 2, 3, 4])
        self.assertEqual(host.api_ports(65532), [65532, 65533, 65534, 65535])
        for base in (0, -1, 65533, True, "8080"):
            with self.subTest(base=base), self.assertRaisesRegex(RuntimeError, "base port"):
                host.initialize(REV, "2"*64, "cutover-" + "1"*32, DIGESTS, base_port=base)
        self.command.assert_not_called()

    def test_vacant_seats_still_require_unused_torii_ports(self):
        self.bind.side_effect = [None, None, None, OSError("in use")]
        with self.assertRaisesRegex(RuntimeError, "127.0.0.1:8083"):
            self.inspect()
        self.assertEqual([call.args[0] for call in self.bind.call_args_list],
                         [("127.0.0.1", p) for p in PORTS])

    def test_vacant_seats_require_the_peer_listeners_too(self):
        self.bind.side_effect = [None] * 6 + [OSError("in use")]
        with self.assertRaisesRegex(RuntimeError, "P2P cannot bind 127.0.0.1:21339"):
            host.check_free_ports(host.api_ports(28880), 21337)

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
        (host.UNITS / host.CATALOG_UNITS[0]).touch()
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

    def test_even_a_matching_replay_decision_cannot_initialize_occupied_seats(self):
        _, decision = incompatible_plan(installation(), "2"*64)
        operation = "cutover-" + "4"*32
        with self.assertRaisesRegex(RuntimeError, "cannot authorize empty genesis"):
            host.initialize(REV, "2"*64, operation, DIGESTS, decision)
        self.command.assert_not_called()
        self.assertFalse((host.RUNTIME / operation).exists())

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
        self.command.side_effect = [REV.encode() + b"\n", b""] + [b"not-found\n"] * 12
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
            prepare.assert_called_once_with(output, bins, REV, Path("/private/runtime/taira-inrou-canary"), manifest,
                                            base_port=28880, public_origins=(
                                                "https://taira.sora.org:9442/", "https://taira.sora.org:9444/",
                                                "https://taira.sora.org:9443/", "https://taira.sora.org:9441/"))
            self.assertEqual([call.args[0] for call in self.bind.call_args_list],
                             [("127.0.0.1", p) for p in (*range(28880, 28884), *range(21337, 21341))])
            apply.assert_called_once_with(output, bins, REV, genesis, manifest, host.RUNTIME / "authority", apply=True)
            # Never project away evidence that this was actually a replacement.
            self.command.side_effect = [REV.encode() + b"\n", b""] + [b"not-found\n"] * 12
            apply.return_value = dict(public, previous_network_id=NEXT)
            with self.assertRaisesRegex(RuntimeError, "did not prove full Taira deployment"):
                host.initialize(REV, "2"*64, "cutover-" + "3"*32, DIGESTS, base_port=18080)
            self.assertEqual(prepare.call_args.kwargs, dict(base_port=18080, public_origins=None))
            # A listener may appear between inspection and first installation.
            self.command.side_effect = [REV.encode() + b"\n", b""] + [b"not-found\n"] * 12
            self.bind.side_effect = OSError("in use")
            apply.reset_mock()
            with self.assertRaisesRegex(RuntimeError, "127.0.0.1:28880"):
                host.initialize(REV, "2"*64, "cutover-" + "4"*32, DIGESTS)
            apply.assert_not_called()
            self.command.side_effect = [REV.encode(), b""] + [b"not-found\n"] * 8
            prepare.side_effect = lambda *a, **kw: (host.UNITS / host.CATALOG_UNITS[0]).touch()
            with self.assertRaisesRegex(RuntimeError, "occupies Taira"):
                host.initialize(REV, "2"*64, "cutover-" + "5"*32, DIGESTS)
            apply.assert_not_called()


if __name__ == "__main__":
    unittest.main()
