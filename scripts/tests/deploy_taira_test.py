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
import time
import unittest
from unittest.mock import patch

SCRIPTS = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(SCRIPTS))
import deploy_taira as deploy
import render_taira_edge_nginx_conf as edge
import taira_deploy_host as host
import taira_kusd_commission as dual
import taira_validator_unit as units
from tests.taira_kusd import test_commission as reviewed
from tests.taira_kusd.test_later_runs import verified

# The separate network. Neither older network is admitted.
ORIGINAL = deploy.constants.NETWORK_ID
NETWORK = deploy.constants.network_id_from_genesis_hash("ab" * 31 + "ad")
REV = "a" * 40
OLD = "b" * 40
PORTS = [25880, 25881, 25882, 25883]
RENDERER = hashlib.sha256((SCRIPTS / "taira_validator_unit.py").read_bytes()).hexdigest()
DIGESTS = {name: ("%064x" % i) for i, (name, _) in enumerate(host.guest.UPDATE_BINARIES, 1)}
NEXT = deploy.constants.network_id_from_genesis_hash("1"*64)
THIRD = deploy.constants.network_id_from_genesis_hash("5"*64)
OPERATOR = "ed0120" + "A"*64
PROOF = dict(commit=OLD, receipt_sha256="c"*64, network_id=NETWORK)


def installation(network=NETWORK):
    return dict(schema="taira.runtime-deployment.v2", provider="ovh", network_id=network,
                public_origin=host.guest.public_origin(network), config_root=str(host.CONFIG), config_release=OLD,
                runtime_root=str(host.RUNTIME), state_root=str(host.STATE), ports=PORTS,
                genesis_manifest=str(host.RUNTIME / "run/network/genesis.json"), roles=list(host.ROLES),
                replay_floor=120, renderer_sha256=RENDERER, config_filename="config.toml",
                kura_hash_journal=host.JOURNALS[0], current=dict(kind="observed-installation", commit=OLD,
                daemons={r: dict(command=f"{host.CONFIG}/{r}/current/bin/iroha3d_taira",
                                 resolved=f"{host.CONFIG}/{r}/releases/{OLD}/bin/iroha3d_taira",
                                 size=1200000, sha256="3"*64) for r in host.ROLES}))


def reviewed_packet(commit, build):
    """The real packet rules on the synthetic evidence of tests/taira_kusd, for this commit and build."""
    fixture = reviewed.TestCommission()
    fixture.setUp()
    fixture.x["observation"]["plan"].update(commit=commit, build_receipt_sha256=build)
    fixture.x["observation"]["plan"]["derivation"]["commit"] = commit
    pin = dual.c.canonical_sha256(fixture.x["observation"]["plan"])
    fixture.x["plan_sha256"] = fixture.p.lines[-1]["plan_sha256"] = pin
    body = reviewed.encode(fixture.p.lines)
    fixture.x.update(services_jsonl=body.decode(), services_sha256=reviewed.digest(body),
                     expires_at=fixture.x["since"] + 86400)
    return reviewed.request(fixture.x)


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
        self.state = self.directory / ".iroha/taira-kusd-deploy"
        stack.enter_context(patch.object(Path, "home", return_value=self.directory))
        self.args = deploy.parser().parse_args(["--state-dir", str(self.state)])
        stack.enter_context(deploy.controller_lock(self.state))
        self.profile = dict(signer="3" * 40, zig_sha256="4"*64, cargo_zigbuild_sha256="5"*64, base_port=PORTS[0],
                            identity=str(self.directory / "identity"), known_hosts=str(self.state / "ovh_known_hosts"),
                            edge_user="taira-kusd-edge")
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
        stack.enter_context(patch.object(deploy.founding, "BRIDGE_SELECTION", "6" * 64))   # Filled in with the programs.
        self.steps = stack.enter_context(patch.object(deploy.founding, "_race_steps"))   # So is the evidence of the races.
        stack.enter_context(patch.multiple(deploy.founding, CLOCK_KEY="ed0120" + "7B" * 32))
        self.clock = stack.enter_context(patch.object(dual.time, "time", return_value=104))   # Inside the reviewed period.

    def pinned(self, network=NETWORK):
        """The controller already follows this network."""
        deploy.retry.write_public(self.state / "network.json", {"network_id": network})

    def review(self, commit=REV):
        """Select a reviewed first-install packet."""
        request = reviewed_packet(commit, deploy.update.sha(self.candidate.result.read_bytes()))
        path = self.state / f"commission-{request['digest']}.json"
        if not path.exists():
            deploy.retry.write_public_bytes(path, request["raw"])
        self.args.commission_sha256 = request["digest"]
        return request

    def attempted(self, commit=OLD):
        """The marker of a first installation that started."""
        request = self.review(commit)
        marker = dual.marker(json.loads(request["raw"]), commit, "cutover-" + "4"*32)
        deploy.retry.write_public(self.state / "commission-attempt.json", marker)
        return request, marker

    def test_controller_lock_rejects_overlap_and_nonprivate_directory(self):
        with self.assertRaises(BlockingIOError), deploy.controller_lock(self.state):
            self.fail("two controllers must not overlap")
        self.state.chmod(0o755)
        with self.assertRaises(RuntimeError), deploy.controller_lock(self.state):
            self.fail("shared directory admitted")

    def test_first_run_pins_operator_choices_once_and_rejects_silent_rotation(self):
        self.args.identity = Path(self.profile["identity"])
        self.args.known_hosts = self.pin
        self.args.base_api_port = PORTS[0]
        self.args.edge_user = "taira-kusd-edge"
        tools = {"zig": (Path("/zig"), "4" * 64), "cargo-zigbuild": (Path("/cargo-zigbuild"), "5" * 64)}
        with patch.object(deploy.build, "inspect_build_tools", return_value=tools), \
             patch.object(sys.stdin, "isatty", return_value=True), patch("builtins.input", return_value="yes") as prompt:
            for name, value, reason in (("edge_user", "taira-edge", "dedicated edge account"),
                                        ("base_api_port", 28880, "isolated validator ports")):
                with patch.object(self.args, name, value), self.assertRaisesRegex(RuntimeError, reason):
                    APPROVE(self.args, self.profile["signer"])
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
            self.assertEqual(profile["base_port"], 25880)
            self.assertEqual(profile["edge_user"], "taira-kusd-edge")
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

    def test_retained_renderer_uses_only_exact_local_evidence(self):
        previous = self.state / ("attempt-" + "a"*24)
        previous.mkdir(mode=0o700)
        path = previous / "taira_validator_unit.py"
        source = b"retained signed renderer"
        record = dict(renderer_sha256=deploy.update.sha(source), config_release=OLD)
        deploy.retry.write_public_bytes(path, source)
        with patch.object(subprocess, "check_output", return_value=b"other") as git:
            self.assertEqual(deploy.retained_renderer(record, self.state), source)
            git.assert_not_called()
            path.write_bytes(b"changed")
            with self.assertRaisesRegex(RuntimeError, "retained renderer"):
                deploy.retained_renderer(record, self.state)
            git.assert_called_once()
            git.return_value = source
            self.assertEqual(deploy.retained_renderer(record, self.state), source)

    def test_catalog8_requires_owner_transition(self):
        self.pinned()
        self.remote.return_value = {"action": "catalog8-occupied"}
        with self.assertRaisesRegex(RuntimeError, "BPNG catalog8"):
            deploy.deploy(self.args)
        self.build.assert_not_called()
        self.local.assert_not_called()

    def test_discovered_installation_builds_observes_updates_and_pins_network(self):
        # A network that this controller did not found is no longer adopted.
        with self.assertRaisesRegex(RuntimeError, "unanchored seats require commissioning"):
            deploy.deploy(self.args)
        self.remote.assert_not_called()
        self.pinned()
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
        self.remote.side_effect = [self.remote.return_value, verified(REV, NETWORK)]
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
        request, marker = self.attempted()
        observed = dict(action="adopt", deployment=installation(NEXT),
                        commissioning=dict(PROOF, network_id=NEXT))
        self.head.return_value = (OLD, self.profile["signer"])
        self.build.return_value = deploy.build.Release(OLD, self.candidate.result, {}, DIGESTS)
        answers = [observed, dict(commit=OLD, network_id=NEXT, verified=True), observed]
        changed = dict(observed, commissioning=dict(observed["commissioning"], receipt_sha256="d"*64))
        self.remote.side_effect = json.loads(json.dumps([*answers[:2], changed]))
        with self.assertRaisesRegex(RuntimeError, "recovery proof changed"):
            deploy.deploy(self.args)
        self.assertFalse((self.state / "network.json").exists())
        self.remote.reset_mock()
        self.remote.side_effect = json.loads(json.dumps(answers))
        deploy.deploy(self.args)
        self.assertEqual([call.args[2:5] for call in self.remote.call_args_list], [
            ("inspection", "inspect_host", None), ("verify", "verify_running", NEXT), ("recovered", "inspect_host", None)])
        for call in (self.remote.call_args_list[0], self.remote.call_args_list[2]):
            self.assertEqual(call.args[5:], (PORTS, RENDERER, OLD, request, marker))
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NEXT})
        self.local.assert_not_called()

    def test_missing_or_mismatched_proof_never_pins_an_advertised_network(self):
        self.head.return_value = (OLD, self.profile["signer"])
        self.attempted()
        for proof in ({}, dict(PROOF, network_id=NEXT), dict(PROOF, commit=REV), dict(PROOF, receipt_sha256="")):
            self.remote.return_value = dict(action="adopt", deployment=installation(), commissioning=proof)
            with self.subTest(proof=proof), self.assertRaisesRegex(RuntimeError, "commissioning evidence|root changed"):
                deploy.deploy(self.args)
            self.assertFalse((self.state / "network.json").exists())
        # A perfect proof of an older network is not adopted either.
        for network in (host.guest.ORIGINAL_TAIRA, host.guest.REPLACEABLE_TAIRA):
            self.remote.return_value = dict(action="adopt", deployment=installation(network),
                                            commissioning=dict(PROOF, network_id=network))
            with self.subTest(network=network), self.assertRaisesRegex(RuntimeError, "prior network cannot be adopted"):
                deploy.deploy(self.args)
            self.assertFalse((self.state / "network.json").exists())
        self.args.commission_sha256 = None
        self.pinned(NEXT)
        self.remote.return_value = dict(action="adopt", deployment=installation(), commissioning=PROOF)
        with self.assertRaisesRegex(RuntimeError, "network or installation root changed"):
            deploy.deploy(self.args)
        self.assertEqual(self.remote.call_args.args[4], NEXT)
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NEXT})
        self.build.assert_not_called()

    def test_fresh_uses_signed_transfer_and_native_full_completion(self):
        request = self.review()
        new_network = deploy.constants.network_id_from_genesis_hash("1"*64)
        self.remote.side_effect = [
            {"action": "initialize"}, {},
            dict(completed=True, commit=REV, network_id=new_network, qualification_scope="full_inrou"),
            dict(commit=REV, network_id=new_network, verified=True),
            dict(action="adopt", commissioning=dict(network_id=new_network))]
        deploy.deploy(self.args)
        path = next(self.state.glob("attempt-*/transfer-plan.json"))
        plan = deploy.read(path)
        self.assertEqual(plan["expected_commit"], plan["controller_commit"])
        self.assertEqual(plan["runtime_root"], "/data/taira-kusd/private/runtime/taira-public-reset")
        self.assertEqual(plan["preparation"]["sha256"], deploy.update.sha(self.candidate.result.read_bytes()))
        self.assertEqual(self.local.call_args.args[0], "taira_release_transfer.py")
        inspected, ready, installed, _, again = self.remote.call_args_list
        self.assertEqual(inspected.args[4:], (None, PORTS, RENDERER, REV, request, None))
        self.assertEqual(ready.args[2:], ("ready", "ready", REV, plan["preparation"]["sha256"], DIGESTS, 25880, request))
        marker = deploy.read(self.state / "commission-attempt.json")
        self.assertEqual(installed.args[2:], ("first-install", "initialize", REV, plan["preparation"]["sha256"],
                                              marker["operation"], DIGESTS, None, 25880, None, request))
        self.assertEqual(again.args[4:], (None, PORTS, RENDERER, REV, request, marker))
        self.assertEqual(deploy.read(self.state / "network.json")["network_id"], new_network)
        self.assertTrue(deploy.read(path.parent / "completed.json")["fresh_genesis"])

    def test_a_founding_that_cannot_end_in_time_uses_up_no_attempt(self):
        expires = json.loads(self.review()["raw"])["expires_at"]
        last = expires - dual.FOUNDING_TIME - dual.HANDOVER_TIME
        self.remote.return_value = {"action": "initialize"}
        self.clock.return_value = last + 1
        with self.assertRaisesRegex(ValueError, "a founding needs 390 minutes"):
            deploy.deploy(self.args)
        self.build.assert_not_called()
        # The transfer of the release may take too long as well.
        self.clock.return_value = last
        self.local.side_effect = lambda *_: setattr(self.clock, "return_value", last + 1)
        with self.assertRaisesRegex(ValueError, "a founding needs 390 minutes"):
            deploy.deploy(self.args)
        self.local.assert_called_once()
        # And so may the last question to the host.
        self.clock.return_value, self.local.side_effect = last, None
        self.remote.side_effect = lambda *args: (setattr(self.clock, "return_value", last + (args[2] == "ready"))
                                                 or {"action": "initialize"})
        with self.assertRaisesRegex(ValueError, "a founding needs 390 minutes"):
            deploy.deploy(self.args)
        self.assertEqual({call.args[2] for call in self.remote.call_args_list}, {"inspection", "ready"})
        self.assertEqual(list(self.state.glob("commission-attempt.json")), [])

    def test_a_refusal_of_the_host_right_before_the_record_uses_up_no_attempt(self):
        self.review()
        answers = {"inspection": {"action": "initialize"}, "first-install": self.founded()}
        def remote(route, attempt, name, function, *args):
            if name == "ready":
                self.local.assert_called_once()   # The release is there, so its import is checked as well.
                raise RuntimeError("ready failed. Check the retained host attempt")
            return answers[name]
        self.remote.side_effect = remote
        with self.assertRaisesRegex(RuntimeError, "ready failed"):
            deploy.deploy(self.args)
        self.assertEqual([call.args[2] for call in self.remote.call_args_list], ["inspection", "ready"])
        self.assertEqual(list(self.state.glob("commission-*t.json")), [])

    def test_a_release_without_its_selection_id_stops_before_everything_else(self):
        self.review()
        for value in (None, "", "5" * 63, "A" * 64):
            with self.subTest(value), patch.object(deploy.founding, "BRIDGE_SELECTION", value), \
                    self.assertRaisesRegex(ValueError, "selection id of this release is not filled in yet"):
                deploy.deploy(self.args)
        self.steps.side_effect = ValueError("the evidence of the race steps is not filled in yet: start")
        with self.assertRaisesRegex(ValueError, "evidence of the race steps"):
            deploy.deploy(self.args)
        self.steps.side_effect = None
        for wrong in (None, "ed0120" + "7b" * 32, "ed0120" + "7B" * 31, deploy.founding.OPERATOR):
            with patch.object(deploy.founding, "CLOCK_KEY", wrong), self.assertRaisesRegex(
                    ValueError, "not filled in yet|needs an Ed25519 public key of its own"):
                deploy.deploy(self.args)
        for call in (self.head, self.signed, self.approve, self.remote, self.build, self.local):
            call.assert_not_called()
        self.assertEqual(list(self.state.glob("attempt-*")), [])

    def test_no_fresh_genesis_on_prior_ledger_or_failed_probe(self):
        deploy.retry.write_public(self.state / "network.json", {"network_id": NETWORK})
        self.remote.side_effect = [RuntimeError("offline"), {"action": "initialize"}]
        for reason in ("offline", "requires a reviewed commission packet"):
            with self.assertRaisesRegex(RuntimeError, reason):
                deploy.deploy(self.args)
        self.build.assert_not_called()
        self.local.assert_not_called()

    def test_failed_existing_update_never_retries_as_fresh(self):
        self.pinned()
        self.local.side_effect = [None, RuntimeError("replay mismatch")]
        with self.assertRaisesRegex(RuntimeError, "replay mismatch"):
            deploy.deploy(self.args)
        self.remote.assert_called_once()
        self.assertFalse(list(self.state.glob("attempt-*/completed.json")))
        self.assertTrue((self.state / "network.json").exists())

    def test_preserve_ledger_rejects_vacancy_before_build_or_transfer(self):
        self.args.preserve_ledger = True
        self.remote.return_value = {"action": "initialize"}
        with self.assertRaisesRegex(RuntimeError, "unanchored seats require commissioning"):
            deploy.deploy(self.args)
        self.review()
        with self.assertRaisesRegex(RuntimeError, "invalid first-install request"):
            deploy.deploy(self.args)
        self.remote.assert_not_called()
        self.assertFalse((self.state / "network.json").exists())
        self.args.commission_sha256 = None
        self.pinned()
        with self.assertRaisesRegex(RuntimeError, "requires a reviewed commission packet"):
            deploy.deploy(self.args)
        self.remote.assert_called_once()
        self.build.assert_not_called()
        self.local.assert_not_called()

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
        self.assertNotIn("first block decides", stream.getvalue())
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
        self.pinned()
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
        self.pinned()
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

    def approve_exception(self, network=NETWORK, key=OPERATOR):
        self.enterContext(patch.object(host.guest, "REPLACEABLE_TAIRA", NETWORK))
        self.args.replace_network, self.args.sccp_operator_public_key = network, key

    def refused(self, reason="no existing network may be replaced"):
        """It stops before SSH, a build or a change of the anchor."""
        anchor = self.state / "network.json"
        before = anchor.read_bytes() if anchor.exists() else None
        with self.assertRaisesRegex(RuntimeError, reason):
            deploy.deploy(self.args)
        self.assertEqual(anchor.read_bytes() if anchor.exists() else None, before)
        for call in (self.remote, self.build, self.local):
            call.assert_not_called()
        self.assertFalse(list(self.state.glob("attempt-*/completed.json")))

    def founded(self, **changes):
        return dict(completed=True, commit=REV, qualification_scope="full_inrou", network_id=NEXT) | changes

    def test_owner_exception_replaces_only_its_named_network_and_rotates_the_anchor_last(self):
        self.approve_exception()
        self.refused()
        self.pinned()
        self.refused()

    def test_unconfined_validator_after_the_replacement_fails_with_the_new_anchor_and_can_be_repeated(self):
        """First installation: the anchor follows the proof, the marker allows the repeat."""
        self.review()
        unconfined, installed = True, False
        running = json.loads(json.dumps(installation(NEXT)).replace(OLD, REV))
        def remote(route, attempt, name, function, *args):
            nonlocal installed
            if name in ("inspection", "ready") and not installed:
                return {"action": "initialize"}
            if function == "inspect_host":
                self.assertEqual(args[-1], deploy.read(self.state / "commission-attempt.json"))
                return dict(action="adopt", deployment=json.loads(json.dumps(running)),
                            commissioning=dict(PROOF, commit=REV, network_id=NEXT))
            if name == "verify":
                if unconfined:
                    raise RuntimeError("taira-validator-2 runs under AppArmor label 'unconfined'")
                return dict(commit=REV, network_id=NEXT, verified=True)
            self.assertEqual((name, function, installed), ("first-install", "initialize", False))
            installed = True
            return self.founded()
        self.remote.side_effect = remote
        for _ in range(2):
            with self.assertRaisesRegex(RuntimeError, "unconfined"):
                deploy.deploy(self.args)
            self.assertFalse((self.state / "network.json").exists())
            self.assertFalse(list(self.state.glob("attempt-*/completed.json")))
        unconfined = False
        deploy.deploy(self.args)
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NEXT})
        self.assertEqual(len(list(self.state.glob("attempt-*/completed.json"))), 1)

    def test_owner_exception_rejects_other_networks_missing_operators_and_reuse(self):
        for network, key, reason in ((NEXT, OPERATOR, "no existing network may be replaced"),
                                     (NETWORK, None, "no existing network may be replaced"),
                                     (NETWORK, "ed0120" + "a"*64, "no existing network may be replaced"),
                                     (None, OPERATOR, "requires --replace")):
            with self.subTest(network=network, key=key):
                self.approve_exception(network, key)
                self.refused(reason)
        self.approve_exception()
        self.args.preserve_ledger = True
        self.refused()

    def test_plan_names_the_replacement_and_refuses_any_other_network(self):
        argv = ["deploy", "--plan-only", "--sccp-operator-public-key", OPERATOR, "--replace-network"]
        for network in (host.guest.REPLACEABLE_TAIRA, NETWORK, NEXT, ORIGINAL):
            for arguments in ([*argv, network], [argv[0], *argv[4:], network], argv[:4]):
                with self.subTest(arguments=arguments[1:]), patch.object(sys, "argv", arguments), \
                        self.assertRaisesRegex(RuntimeError, "no network replacement or operator override"):
                    deploy.main()
        self.remote.assert_not_called()

    def test_failed_or_unproved_replacement_keeps_the_original_anchor(self):
        """First installation: an unproved answer of the host never becomes the anchor."""
        self.review()
        unproved, older = "did not complete", "unexpected incumbent"
        for change, reason in ((dict(completed=False), unproved), (dict(bpng_archive={"status": "unverified"}), unproved),
                               (dict(commit=OLD), unproved), (dict(qualification_scope="core_testnet"), unproved),
                               (dict(network_id="other"), "canonical checked hash"),
                               (dict(network_id=host.guest.ORIGINAL_TAIRA), older),
                               (dict(network_id=host.guest.REPLACEABLE_TAIRA), older)):
            self.remote.side_effect = [{"action": "initialize"}, {}, self.founded(**change)]
            with self.subTest(change=change), self.assertRaisesRegex((RuntimeError, ValueError), reason):
                deploy.deploy(self.args)
            self.assertFalse((self.state / "network.json").exists())
            (self.state / "commission-attempt.json").unlink()   # Every case is a first attempt of its own.
        self.assertFalse(list(self.state.glob("attempt-*/completed.json")))

    def lose_the_connection(self, **changes):
        """Complete the first installation on the host and drop its answer."""
        self.review()
        self.lost = None
        running = json.loads(json.dumps(installation(NEXT)).replace(OLD, REV))
        def remote(route, attempt, name, function, *args):
            if function == "initialize":
                self.lost = args[2]
                raise RuntimeError("first-install failed. Check the retained host attempt")
            if function == "ready":
                return {}
            if function == "verify_running":
                self.assertEqual(args[0], NEXT)
                return dict(commit=REV, network_id=NEXT, verified=True)
            self.assertEqual((function, args[0]), ("inspect_host", None))
            if self.lost is None:
                return {"action": "initialize"}
            self.assertEqual(args[-1]["operation"], self.lost)
            return dict(action="adopt", deployment=json.loads(json.dumps(running)) | changes.get("deployment", {}),
                        commissioning=dict(PROOF, commit=REV, network_id=NEXT) | changes.get("commissioning", {}))
        self.remote.side_effect = remote
        with self.assertRaisesRegex(RuntimeError, "first-install failed"):
            deploy.deploy(self.args)
        self.assertFalse((self.state / "network.json").exists())

    def test_replacement_that_completed_after_the_connection_was_lost_is_finished_by_the_next_run(self):
        self.lose_the_connection()
        deploy.deploy(self.args)
        self.assertEqual(deploy.read(self.state / "network.json"), {"network_id": NEXT})
        self.assertEqual([call.args[3] for call in self.remote.call_args_list].count("initialize"), 1)
        # The anchor was written once. The packet is not accepted a second time.
        self.remote.reset_mock()
        with self.assertRaisesRegex(RuntimeError, "invalid first-install request"):
            deploy.deploy(self.args)
        self.remote.assert_not_called()

    def test_recovery_never_follows_an_unproved_or_unrelated_network(self):
        for changes, reason in ((dict(commissioning=dict(commit=OLD)), "missing completed Taira"),
                                (dict(commissioning=dict(network_id=NETWORK)), "root changed"),
                                (dict(commissioning=dict(receipt_sha256="")), "missing completed Taira"),
                                (dict(deployment=dict(network_id=NETWORK)), "root changed"),
                                (dict(deployment=dict(runtime_root="/private/runtime/taira-public-reset")), "root changed"),
                                (dict(deployment=dict(config_root="/srv/taira")), "daemon identity differs")):
            with self.subTest(changes=changes):
                self.lose_the_connection(**changes)
                with self.assertRaisesRegex((RuntimeError, ValueError), reason):
                    deploy.deploy(self.args)
                self.assertFalse((self.state / "network.json").exists())
            (self.state / "commission-attempt.json").unlink()
        # A record of an earlier replacement in this folder stops everything.
        old = self.state / "attempt-old"
        old.mkdir(mode=0o700)
        deploy.retry.write_public(old / "replacement.json", {})
        self.remote.reset_mock()
        with self.assertRaisesRegex(RuntimeError, "no prior replacements"):
            deploy.deploy(self.args)
        self.remote.assert_not_called()

    def test_first_install_rejects_replacement_receipts_before_pinning_a_network(self):
        self.review()
        for extra in (dict(previous_network_id=NETWORK), dict(bpng_archive={"status": "archived"})):
            self.remote.side_effect = [{"action": "initialize"}, {}, self.founded(**extra)]
            with self.subTest(extra=extra), self.assertRaisesRegex(RuntimeError, "did not complete"):
                deploy.deploy(self.args)
            self.assertEqual(self.remote.call_args.args[3], "initialize")
            self.assertFalse((self.state / "network.json").exists())
            # The marker of the first attempt stays and forbids a second genesis.
            self.remote.side_effect = [{"action": "initialize"}]
            with self.assertRaisesRegex(RuntimeError, "never replay a prior commission"):
                deploy.deploy(self.args)
            (self.state / "commission-attempt.json").unlink()
        self.assertFalse(list(self.state.glob("attempt-*/completed.json")))
        self.assertFalse(list(self.state.glob("attempt-*/bpng-archive.json")))

    def test_rejects_unconfirmed_or_reduced_fresh_result(self):
        self.review()
        self.remote.side_effect = [{"action": "initialize"}, {}, dict(completed=True, commit=REV,
                                   network_id=NETWORK, qualification_scope="core_testnet")]
        with self.assertRaisesRegex(RuntimeError, "did not complete"):
            deploy.deploy(self.args)
        self.assertFalse((self.state / "network.json").exists())

    def test_same_release_proves_readiness_and_all_binary_digests_without_restart(self):
        self.pinned()
        self.head.return_value = (OLD, self.profile["signer"])
        self.build.return_value = deploy.build.Release(OLD, self.candidate.result, {}, DIGESTS)
        self.remote.side_effect = [self.remote.return_value, verified(OLD, NETWORK)]
        deploy.deploy(self.args)
        self.assertEqual(self.remote.call_args.args[3], "verify_running")
        self.assertEqual(self.remote.call_args.args[-2:], (DIGESTS, list(deploy.founding.SIGNING_ALGORITHMS)))
        self.local.assert_not_called()

    def test_dry_run_requires_no_host_keys_build_or_ssh(self):
        stream = io.StringIO()
        with contextlib.redirect_stdout(stream), patch.object(sys, "argv", ["deploy", "--plan-only"]):
            deploy.main()
        self.assertIn("compatible update or full_inrou on vacant seats", stream.getvalue())
        for line in deploy.founding.choices():
            self.assertIn(f"  {line}\n", stream.getvalue())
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
                        b'    return {"values": list(args)}\n'
                        b'def ready(*args):\n'
                        b'    import taira_kusd_commission as dual\n'
                        b'    return {"rules": dual.SCHEMA, "commit": args[0]}\n'
                        b'def replacement_outcome(*args):\n'
                        b'    from taira_deploy_history import verify_archive\n'
                        b'    return {"archive": verify_archive.__name__}\n')
            return raw
        with patch.object(deploy.retry, "validate_ovh_guest", return_value=[sys.executable, "-I", "-"]), \
             patch.object(deploy.retry, "public_record", side_effect=source):
            self.assertEqual(REMOTE({"guest_ssh": {}}, self.state, "probe", "inspect_host", NETWORK, PORTS),
                             {"values": [NETWORK, PORTS]})
            self.assertEqual(REMOTE({"guest_ssh": {}}, self.state, "unpinned", "inspect_host", None, PORTS),
                             {"values": [None, PORTS]})
            self.assertEqual(REMOTE({"guest_ssh": {}}, self.state, "ready", "ready", REV, {"raw": b"packet"}),
                             {"rules": dual.SCHEMA, "commit": REV})
            self.assertEqual(REMOTE({"guest_ssh": {}}, self.state, "outcome", "replacement_outcome", "cutover", {}),
                             {"archive": "verify_archive"})
            with self.assertRaisesRegex(RuntimeError, "unfinished signed reset") as error:
                REMOTE({"guest_ssh": {}}, self.state, "pending", "inspect_host", "pending", PORTS)
            self.assertNotIn("private details", str(error.exception))

    def test_the_operator_sees_the_progress_of_the_worker_and_nothing_else(self):
        worker = ("import sys, time\n"
                  "print('private detail\\n[Taira] first\\n[Taira] \\x1b[2J\\n [Taira] no', file=sys.stderr, flush=True)\n"
                  "time.sleep(3)\n"
                  "print('[Taira] second\\n[Taira] unfinished', end='', file=sys.stderr)\n"
                  "print('{}')\n")
        seen = []
        class Terminal(io.StringIO):
            def write(self, text):
                seen.append((time.monotonic(), text))
                return len(text)
        for name, code in (("finished", worker), ("failed", worker + "sys.exit(1)")):
            seen.clear()
            with patch.object(deploy.retry, "validate_ovh_guest", return_value=[sys.executable, "-I", "-c", code]), \
                 contextlib.redirect_stderr(Terminal()):
                if name == "failed":
                    with self.assertRaisesRegex(RuntimeError, "failed. Check"):
                        REMOTE({"guest_ssh": {}}, self.state, name, "initialize")
                else:
                    self.assertEqual(REMOTE({"guest_ssh": {}}, self.state, name, "initialize"), {})
            self.assertEqual("".join(text for _, text in seen), "[Taira] first\n[Taira] second\n")
            # The first line comes while the worker still runs, not at its end.
            self.assertGreater(seen[-1][0] - seen[0][0], 1)
            self.assertIn(b"private detail\n", (self.state / f"{name}.stderr").read_bytes())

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
        self.config = str(host.CONFIG)   # The path in the rendered unit.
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
        # The packet rules are real. Only the observation of the older networks is a stand-in.
        stack.enter_context(patch.object(dual, "AUTHORITY", host.RUNTIME / "authority"))
        self.clock = stack.enter_context(patch.object(dual.time, "time", return_value=104))
        self.before = stack.enter_context(patch.object(dual, "inspect", return_value={"prior": 1}))
        self.recheck = stack.enter_context(patch.object(dual, "recheck"))
        self.change = lambda inventory: None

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
                                config_file="config.toml").replace(self.config, str(host.CONFIG))
            if update:
                unit = unit.replace(f"{host.CONFIG}/{role}/current/bin/iroha3d_taira",
                                    f"{host.RUNTIME}/release-{REV}-update-{'1'*32}/bin/iroha3d_taira")
            host.unit_path(role).write_text(unit)

    def inspect(self, commit=OLD):
        return host.inspect_host(NETWORK, PORTS, RENDERER, commit)

    def recover(self, commit=OLD, ports=PORTS):
        """Inspect without a pin, as the controller does."""
        request = reviewed_packet(commit, "2"*64)
        marker = dual.marker(json.loads(request["raw"]), commit, "cutover-" + "4"*32)
        return host.inspect_host(None, ports, RENDERER, commit, request, marker)

    def commission(self, *, updated=False, ports=PORTS):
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
        validators, clients, seats = [], [], []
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
            # The installer has moved the keys out of the attempt, whose folders it needs to the end.
            (attempt / "pq" / role).mkdir(mode=0o700, parents=True)
            kept = host.STATE / role / "pq-finality"
            kept.mkdir(mode=0o700)
            (kept / "pins.norito").write_bytes(b"the four public keys")
            seats.append(dict(validator=role, source_path=str(attempt / "pq" / role / "pq-finality"),
                              pins_sha256=hashlib.sha256(b"the four public keys").hexdigest(), enrollment_sha256=f"{i}"*64))
            validators.append(dict(slug=role, systemd_unit=unit.name,
                                   systemd_unit_sha256=hashlib.sha256(unit.read_bytes()).hexdigest(), service_root=str(host.CONFIG / role),
                                   state_root=str(host.STATE / role), artifacts=artifacts))
            clients.append(dict(slug=role, probe_origin=f"http://127.0.0.1:{ports[i]}/"))
        inventory = dict(schema="iroha.taira.public-reset.executor-inventory.v1", qualification_scope="full_inrou",
                         chain_id=deploy.constants.CHAIN_ID, chain_discriminant=369, next_genesis_hash="1"*64,
                         deployment_id=deployment_id, revision=dict(commit=OLD), authorization_nonce=nonce,
                         inrou_stage_tree_sha256="3"*64, inrou_canary=dict(stage_tree_sha256="3"*64),
                         operator_public_key="ed0120" + "A"*64, validators=validators, validator_clients=clients,
                         beacon_bootstrap=None, pq_bootstrap=dict(genesis_manifest=list(b"{}"), seats=seats))
        self.change(inventory)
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
            record = dict(installation(NEXT), ports=ports, genesis_manifest=str(attempt / "network/genesis.json"))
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
        with self.assertRaisesRegex(RuntimeError, "require a bound attempt"):
            host.inspect_host(None, PORTS, RENDERER, OLD)
        row = self.recover()
        self.assertEqual(row["commissioning"], dict(PROOF, receipt_sha256=self.receipt, network_id=NEXT))
        self.assertEqual(row["deployment"]["network_id"], NEXT)
        self.assertEqual(host.guest.NETWORK, NEXT)
        self.assertEqual((self.genesis.call_count, self.identity.call_count, self.probe.call_count), (4, 4, 4))
        self.locks.assert_called_once()

    def test_recovery_needs_the_keys_of_each_validator_exactly_once(self):
        attempt = self.commission()
        last = host.ROLES[3]
        kept, left = host.STATE / last / "pq-finality", attempt / "pq" / last / "pq-finality"
        pins = (kept / "pins.norito").read_bytes()
        for number, (change, undo) in enumerate((
                (lambda: left.mkdir(), lambda: left.rmdir()), (lambda: left.symlink_to("gone"), lambda: left.unlink()),
                (lambda: (kept / "pins.norito").write_bytes(b"other"), lambda: (kept / "pins.norito").write_bytes(pins)),
                (lambda: kept.chmod(0o755), lambda: kept.chmod(0o700)),
                (lambda: kept.rename(kept.with_name("x")), lambda: kept.with_name("x").rename(kept)))):
            change()
            with self.subTest(number), self.assertRaises((RuntimeError, OSError)):
                self.recover()
            undo()
        self.assertEqual(self.recover()["commissioning"]["network_id"], NEXT)

    def test_recovery_refuses_an_inventory_with_other_seats_or_units(self):
        whole = "commissioning inventory differs"
        for number, (change, message) in enumerate((
                (lambda v: v.update(pq_bootstrap=None), whole), (lambda v: v.update(beacon_bootstrap=v["pq_bootstrap"]), whole),
                (lambda v: v["pq_bootstrap"].update(genesis_manifest=list(b"[]")), "manifest or NetworkId changed"),
                (lambda v: v["pq_bootstrap"]["seats"].reverse(), "does not match the commissioned"),
                (lambda v: v["pq_bootstrap"]["seats"].pop(), "shorter"),
                (lambda v: v["validators"][2].update(systemd_unit_sha256="0"*64), "taira-validator-3 does not match the commissioned"))):
            if number:
                self.doCleanups()
                self.setUp()
            self.change = change
            self.commission()
            with self.subTest(number), self.assertRaisesRegex((RuntimeError, ValueError), message):
                self.recover()

    def test_unpinned_completed_update_requires_its_original_commissioning(self):
        self.commission(updated=True)
        row = host.installation(None, PORTS, RENDERER)
        self.assertEqual(row["action"], "resume")
        self.assertEqual(row["commissioning"], dict(PROOF, receipt_sha256=self.receipt, network_id=NEXT))
        self.identity.assert_called_with(3, expected_commit=REV)
        # A lost pin is recovered for the first installation only.
        with self.assertRaisesRegex(ValueError, "not an initial installation"):
            self.recover()
        self.proven.unlink()
        with self.assertRaises(FileNotFoundError):
            host.installation(None, PORTS, RENDERER)

    def test_recovery_rejects_pending_conflicting_and_missing_native_receipts(self):
        self.commission()
        pending = host.RUNTIME / "journal-v1/other.journal.json"
        pending.touch()
        with self.assertRaisesRegex(RuntimeError, "pending native"):
            self.recover()
        pending.unlink()
        conflict = self.terminal.with_name("a"*64 + ".json")
        deploy.retry.write_public_bytes(conflict, self.terminal.read_bytes())
        with self.assertRaisesRegex(RuntimeError, "ambiguous"):
            self.recover()
        conflict.unlink()
        self.terminal.unlink()
        with self.assertRaisesRegex(RuntimeError, "completed receipt is missing"):
            self.recover()
        self.identity.assert_not_called()

    def test_recovery_rejects_unrelated_inventory_and_changed_genesis_or_live_network(self):
        attempt = self.commission()
        with self.assertRaisesRegex(RuntimeError, "approved isolated profile"):
            self.recover(ports=host.api_ports(28880))
        with self.assertRaisesRegex(RuntimeError, "commissioning inventory"):
            host.installation(None, host.api_ports(28880), RENDERER)
        for path in (attempt / "network/genesis.json", attempt / "network/genesis.expected_hash",
                     host.CONFIG / host.ROLES[0] / "releases" / OLD / "genesis/genesis.json",
                     host.unit_path(host.ROLES[0]), attempt / "assembly/inventory.json"):
            original = path.read_bytes()
            path.write_bytes(original + b"\n")
            with self.subTest(path=path), self.assertRaises(RuntimeError):
                self.recover()
            path.write_bytes(original)
        self.genesis.return_value = "3"*64
        with self.assertRaisesRegex(RuntimeError, "retained genesis"):
            self.recover()
        self.genesis.return_value = "1"*64
        self.identity.side_effect = RuntimeError("foreign live network")
        with self.assertRaisesRegex(RuntimeError, "foreign live"):
            self.recover()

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

    def catalog8(self):
        """Model the original four processes with separate Kura locks and systemd projections."""
        ports = host.api_ports(host.OVH_BASE_PORT)
        self.commission(ports=ports)
        self.enterContext(patch.object(host, "CATALOG_ROOT", self.root / "candidates"))
        self.enterContext(patch.object(host, "PROC", self.root / "proc"))
        self.genesis.side_effect = lambda role, height: (ORIGINAL[5:69].lower()
                                                       if role.startswith("peer") else "1"*64)
        base = host.CATALOG_ROOT / "old-catalog"
        executable = base / f"releases/{REV}-{DIGESTS['iroha3d_taira']}/bin/iroha3d_taira"
        executable.parent.mkdir(parents=True)
        executable.touch()
        mounts = "1 0 8:1 / / rw - ext4 /dev/disk rw\n"
        (host.PROC / "self").mkdir(parents=True)
        (host.PROC / "self/mountinfo").write_text(mounts)
        self.props = {}
        for i, name in enumerate(host.CATALOG_UNITS):
            process = host.PROC / str(100 + i)
            (process / "fd").mkdir(parents=True)
            config = base / f"beacon/seat-{host.CATALOG_SEATS[i]}/live.toml"
            config.parent.mkdir(parents=True)
            config.touch()
            cwd = base / f"network/state/peer{i}"
            cwd.mkdir(parents=True)
            lock = base / f"network/storage/peer{i}/.kura.lock"
            lock.parent.mkdir(parents=True)
            lock.touch()
            (process / "fd/22").symlink_to(lock)
            (process / "cwd").symlink_to(cwd)
            (process / "root").symlink_to("/")
            (process / "exe").symlink_to(executable)
            (process / "cmdline").write_bytes(f"{executable}\0--config\0{config}\0--sora\0".encode())
            masks = [f"2 1 0:9 / {base}/network/runtime/taira-runtime-signers rw - tmpfs tmpfs rw\n"]
            for j, seat in enumerate(host.CATALOG_SEATS):
                if j != i:
                    for target in (f"beacon/seat-{seat}", f"network/state/peer{j}",
                                   f"network/storage/peer{j}", f"network/storage/peer{j}-sumeragi-bodies"):
                        masks.append(f"3 1 0:6 /systemd/inaccessible/dir {base}/{target} rw - tmpfs tmpfs rw\n")
            # ReadWritePaths and BindPaths appear as identity mounts of this seat's own paths.
            signer = base / f"network/runtime/taira-runtime-signers/peer{i}.private_key"
            signer.parent.mkdir(parents=True, exist_ok=True)
            signer.touch()
            info = cwd.stat().st_dev
            device = f"{os.major(info)}:{os.minor(info)}"
            for path in (config.parent, config, signer, cwd, lock.parent):
                masks.append(f"4 1 {device} {path} {path} rw - ext4 /dev/disk rw\n")
            (process / "mountinfo").write_text(mounts + "".join(masks))
            fragment = host.UNITS / name
            fragment.touch()
            drop = host.UNITS.with_name("system.control") / (name + ".d/50-MemoryMax.conf")
            drop.parent.mkdir(parents=True)
            drop.touch()
            self.props[name] = dict(Id=name, LoadState="loaded", ActiveState="active", SubState="running",
                MainPID=process.name, ControlPID="0", InvocationID=f"{i+1:032x}", FragmentPath=str(fragment),
                DropInPaths=str(drop) if i else "", NeedDaemonReload="no", Job="", User="root",
                WorkingDirectory=str(cwd), RootDirectory="", RootImage="", BindPaths="", PrivateMounts="no",
                BindReadOnlyPaths="/etc/localtime")
        def command(argv, **kwargs):
            self.assertEqual(argv[:2], ["/usr/bin/systemctl", "show"])
            return "\n".join(f"{k}={v}" for k, v in self.props[argv[-1]].items()).encode()
        self.command.side_effect = command
        return dict(installation(), network_id=NEXT, ports=ports)

    def test_retained_catalog8_requires_its_complete_live_cohort(self):
        with self.assertRaisesRegex(RuntimeError, "must keep running, but its unit files are missing"):
            host.retained_catalog8()
        self.catalog8()
        rows = host.retained_catalog8()
        self.assertEqual(len(rows), 4)
        self.assertEqual({row[1] for row in rows}, {f"{REV}-{DIGESTS['iroha3d_taira']}"})
        self.identity.assert_called_with(3, expected_commit=REV)
        self.assertEqual(host.guest.NETWORK, None)
        self.genesis.side_effect = lambda role, height: "7"*64
        with self.assertRaisesRegex(RuntimeError, "retained genesis differs"):
            host.retained_catalog8()
        self.assertEqual(host.guest.NETWORK, None)
        (host.UNITS / host.CATALOG_UNITS[3]).unlink()
        with self.assertRaisesRegex(RuntimeError, "missing: " + host.CATALOG_UNITS[3]):
            host.retained_catalog8()

    def edge_configuration(self, name, base, ports, extra=""):
        rows = [edge.EdgeValidator(f"{name}-{i}", f"{name}_{i}".replace("-", "_"), "taira.sora.org",
                                   f"127.0.0.1:{base + i}", port) for i, port in enumerate(ports, 1)]
        return edge.render_validator_listeners_conf(
            rows, listen_addresses=["203.0.113.10"], tls_certificate="/var/tls/fullchain.pem",
            tls_certificate_key="/var/tls/privkey.pem") + extra

    def edge_check(self):
        """A check of a candidate against a published file, and the two sets of public listeners."""
        read = deploy.retry.public_record
        self.enterContext(patch.object(deploy.retry, "public_record", side_effect=lambda path, *args, owner, **kw:
                                       read(path, *args, owner=os.getuid(), **kw)))
        published, candidate = self.root / "listeners.conf", self.root / "taira.conf"
        def check(before, after):
            published.write_text(before)
            candidate.write_text(after)
            host.require_retained_routes(dict(incumbent=dict(claims=dict(owned_publication=dict(publication=dict(
                sha256=hashlib.sha256(before.encode()).hexdigest(),
                file=dict(path=str(published), identity=dict(uid=1000))))))), self.root)
        return (check, self.edge_configuration("taira-validator", 28879, (9442, 9444, 9443, 9441)),
                self.edge_configuration("catalog8", 18879, (19441, 19442, 19443, 19444)))

    def test_edge_candidate_keeps_the_routes_of_the_original_network(self):
        check, taira, original = self.edge_check()
        # An unchanged set of listeners passes with new limits, comments and upstream settings.
        for before in (taira, taira + original):
            after = before.replace("# Generated", "#").replace("keepalive", " keepalive")
            check(before, after)
            check(before, before.replace("28880", "38880"))
        shadow = taira.replace("28880", "38880").replace("taira-validator", "taira-other").replace(
            "taira_validator", "taira_other")
        named = "map $http_upgrade $connection_upgrade { default upgrade; '' close; }\n"
        routed = ("map $host $legacy { default 127.0.0.1:18881; }\n"
                  "server { listen 203.0.113.10:9450 ssl; location / { proxy_pass http://${legacy}/a; } }\n")
        for before, after, reason in (
                (taira + original, taira, "drops or changes a route"),
                (taira + original, (taira + original).replace("127.0.0.1:18882", "127.0.0.1:28882"), "drops or changes"),
                # Only the server block changed. It leads to the original network through its upstream.
                (taira + original, (taira + original).replace("server_name taira.sora.org;\n", "", 8), "drops or"),
                (taira + routed, taira + routed.replace("/a;", "/b;"), "drops or changes"),
                (taira, taira + original, "listeners and host names"),
                (taira, shadow.replace("203.0.113.10:9441 ssl", "203.0.113.10:19441 ssl"), "listeners and host names"),
                (taira, taira.replace("listen 203.0.113.10:9441 ssl", "listen 203.0.113.10:9441 ssl default_server"),
                 "listeners and host names"),
                (taira, taira.replace("server_name taira.sora.org", "server_name taira.sora.org other.sora.org"),
                 "listeners and host names"),
                (taira, taira + "proxy_read_timeout 1s;\n", "nginx setting"), (taira, taira + named, "nginx setting")):
            with self.subTest(reason=reason, after=after[-60:]), self.assertRaisesRegex(RuntimeError, reason):
                check(before, after)
        for broken in (taira + "}", taira + "server {", taira + "listen 1", taira + "a 'b;"):
            with self.subTest(broken=broken[-9:]), self.assertRaisesRegex(RuntimeError, "public nginx"):
                check(taira, broken)

    def test_edge_candidate_cannot_hide_a_route_or_change_what_other_sites_share(self):
        check, taira, original = self.edge_check()
        both, tls = taira + original, "ssl_protocols TLSv1.3;\n"
        # Another Taira site on a listener of the original network.
        neighbor = ("server { listen 203.0.113.10:19441 ssl; server_name other.sora.org; ssl_protocols TLSv1.3; "
                    "location / { proxy_pass http://127.0.0.1:28880; } }\n")
        hiding = "server { listen 203.0.113.10:19441 ssl; server_name taira.sora.org; return 200; }\n"
        refused = {
            # Without a `listen` line nginx answers on port 80, and without a name for every host.
            "no listener": (both, both + "server { server_name other.sora.org; return 200; }\n", "listeners and"),
            "nothing": (both, both + "server { return 200; }\n", "listeners and host names"),
            "lost listener": (both, both.replace("listen 203.0.113.10:9441 ssl;", "", 1), "listeners and host names"),
            # nginx takes the first server with the listener and the name, and the first one by default.
            "hidden route": (both, hiding + both, "listeners and host names"),
            "other default": (both, original + taira, "listeners and host names"),
            "lost Taira servers": (both, original, "listeners and host names"),
            "quoted listener": (both, both.replace("ssl;", "ssl; 'listen' 203.0.113.10:19441 ssl;", 1), "listeners and"),
            "lost setting": (tls + both, both, "nginx setting"),
            "repeated setting": (tls + both, tls + tls + both, "nginx setting"),
            "changed setting": (tls + both, tls.replace("1.3", "1.2") + both, "nginx setting"),
            "new include": (both, both.replace("server_name", "include /etc/nginx/a.conf; server_name", 1), "included"),
            "shared TLS": (both + neighbor, both + neighbor.replace("TLSv1.3", "TLSv1.2"), "nginx setting"),
        }
        for name, (before, after, reason) in refused.items():
            with self.subTest(name), self.assertRaisesRegex(RuntimeError, reason):
                check(before, after)
        for name, before, after in (("neighbor", both + neighbor, both + neighbor.replace("28880", "38880")),
                                    ("setting", tls + both, tls + both.replace("28880", "38880")),
                                    ("own TLS", both, both.replace("9441 ssl;", "9441 ssl; ssl_protocols TLSv1.2;", 1)),
                                    ("quotes", tls + both, tls.replace("TLSv1.3", "'TLSv1.3'") + both)):
            with self.subTest(name):
                check(before, after)

    def test_catalog8_guard_rejects_unit_overrides_mount_aliases_and_lost_kura_custody(self):
        self.catalog8()
        first = self.props[host.CATALOG_UNITS[0]]
        for key, value in (("ActiveState", "inactive"), ("FragmentPath", "/other"),
                           ("BindPaths", "/mnt"), ("BindReadOnlyPaths", str(host.CONFIG)),
                           ("RootDirectory", "/other"), ("WorkingDirectory", str(host.STATE / "native/peer0")),
                           ("DropInPaths", "/etc/extra.conf")):
            with self.subTest(key=key), patch.dict(first, {key:value}), self.assertRaises(RuntimeError):
                host.retained_catalog8()
        proc = host.PROC / "100"
        mounts = proc / "mountinfo"
        raw = mounts.read_text()
        base = host.CATALOG_ROOT / "old-catalog"
        for changed in (raw + f"2 1 8:1 {host.STATE} /alias rw - ext4 /dev/disk rw\n",
                        raw + f"2 1 999:1 {base}/network/state/peer0 {base}/network/state/peer0 rw - ext4 /d rw\n",
                        raw + f"2 1 8:1 {base}/network/state/peer1 {base}/network/state/peer1 rw - ext4 /d rw\n",
                        raw.replace("peer1", "peer0"), raw.replace("inaccessible/dir", "other/dir"),
                        raw.replace("old-catalog", "another-catalog")):
            mounts.write_text(changed)
            with self.assertRaisesRegex(RuntimeError, "mount overlaps"):
                host.retained_catalog8()
        mounts.write_text(raw)
        (proc / "fd/22").unlink()
        with self.assertRaisesRegex(RuntimeError, "own Kura store"):
            host.retained_catalog8()

    def test_approved_predecessor_uses_host_evidence_for_the_one_named_network(self):
        deployment = self.catalog8()
        request = dict(network_id=NEXT, sccp_operator=OPERATOR, commit=THIRD)
        with self.assertRaisesRegex(RuntimeError, "one other Taira network"):
            host.approved_predecessor(request, deployment["ports"], RENDERER)
        self.locks.assert_not_called()
        self.enterContext(patch.object(host.guest, "REPLACEABLE_TAIRA", NEXT))
        for role in host.ROLES:
            (host.STATE / role / host.JOURNALS[0]).write_bytes(b"h" * 96)
        found, decision, neighbors = host.approved_predecessor(request, deployment["ports"], RENDERER)
        self.assertEqual((found["network_id"], found["ports"]), (NEXT, deployment["ports"]))
        self.assertEqual(len(neighbors), 4)
        self.assertEqual(decision["decision"], "approved")
        self.assertEqual([row["kura_tip"]["height"] for row in decision["tips"]], [3]*4)
        with self.assertRaises(RuntimeError):
            host.approved_predecessor(request, host.api_ports(18080), RENDERER)
        self.props[host.CATALOG_UNITS[2]]["ActiveState"] = "failed"
        with self.assertRaisesRegex(RuntimeError, "Catalog8 service binding"):
            host.approved_predecessor(request, deployment["ports"], RENDERER)

    def test_outcome_of_a_lost_replacement_rests_on_its_own_host_evidence(self):
        import taira_deploy_history as history

        attempt = self.commission()
        operation = attempt.name
        replacement = dict(network_id=NETWORK, sccp_operator=OPERATOR, commit=OLD)
        started = dict(decision=dict(replacement, decision="approved"), catalog8=[["base", "release", 7, "f"*32]])
        capture = dict(previous_network_id=NETWORK, commit=OLD)
        deploy.retry.write_public(attempt / "owner-decision.json", started)
        deploy.retry.write_public(attempt / "bpng-capture.json", capture)
        def outcome(name=operation, request=replacement):
            return host.replacement_outcome(name, request, PORTS, RENDERER)
        archive = self.enterContext(patch.object(history, "verify_archive", return_value="archive"))
        neighbors = self.enterContext(patch.object(host, "retained_catalog8", return_value=started["catalog8"]))
        found = dict(completed=True, commit=OLD, network_id=NEXT, qualification_scope="full_inrou",
                     decision=started["decision"], bpng_archive="archive", catalog8_undisturbed=True)
        self.assertEqual(outcome(), found)
        archive.assert_called_once_with(attempt, capture, NEXT)
        self.locks.assert_called_once()
        self.assertEqual(self.probe.call_count, 4)
        for failure in (RuntimeError("stopped"), host.subprocess.TimeoutExpired("systemctl", 15), ValueError("pid"),
                        IndexError("parents"), KeyError("MainPID")):
            neighbors.side_effect = failure
            with self.subTest(failure=failure):
                self.assertEqual(outcome(), dict(found, catalog8_undisturbed=False))
        # Another operation, owner decision or release is not this controller's replacement.
        self.assertEqual(outcome("cutover-" + "9"*32), {"completed": False})
        with self.assertRaisesRegex(RuntimeError, "invalid replacement operation"):
            outcome("../authority")
        for change in (dict(network_id=THIRD), dict(sccp_operator="ed0120" + "B"*64), dict(commit=REV)):
            with self.subTest(change=change), self.assertRaisesRegex(RuntimeError, "does not come from this"):
                outcome(request=replacement | change)
        # The pending or rolled back operation has no completed receipt.
        self.terminal.rename(self.terminal.with_suffix(".held"))
        self.assertEqual(outcome(), {"completed": False})
        # Its process can still prepare or apply it after the controller lost the connection.
        with (attempt / "deployment.log").open("x") as log:
            host.fcntl.flock(log, host.fcntl.LOCK_EX)
            with self.assertRaisesRegex(RuntimeError, "still runs on the host. Wait"):
                outcome()
        self.assertEqual(outcome(), {"completed": False})
        self.terminal.with_suffix(".held").rename(self.terminal)
        self.identity.side_effect = RuntimeError("foreign live network")
        with self.assertRaisesRegex(RuntimeError, "foreign live"):
            outcome()

    def test_only_the_original_and_replaceable_networks_use_the_main_public_name(self):
        guest = host.guest
        self.assertNotEqual(guest.REPLACEABLE_TAIRA, guest.ORIGINAL_TAIRA)
        for network in (guest.ORIGINAL_TAIRA, guest.REPLACEABLE_TAIRA):
            self.assertEqual(guest.public_origin(network), "https://taira.sora.org")
        self.assertEqual(guest.public_origin(NEXT), "https://taira.sora.org:9445")
        self.assertEqual(deploy.retry.RESET_ORIGIN, deploy.constants.RESET_ORIGIN)

    def test_approved_predecessor_accepts_a_completed_routine_update(self):
        ports = host.api_ports(28880)
        self.enterContext(patch.object(host.guest, "REPLACEABLE_TAIRA", NEXT))
        self.commission(updated=True, ports=ports)
        for role in host.ROLES:
            (host.STATE / role / host.JOURNALS[0]).write_bytes(b"h" * 64)
        request = dict(network_id=NEXT, sccp_operator=OPERATOR, commit="c"*40)
        with self.assertRaisesRegex(RuntimeError, "original BPNG network must keep running"):
            host.approved_predecessor(request, ports, RENDERER)
        with patch.object(host, "retained_catalog8", return_value=["original"]):
            found, decision, neighbors = host.approved_predecessor(request, ports, RENDERER)
        self.assertEqual(neighbors, ["original"])
        self.assertEqual(found["current"]["kind"], "completed-update")
        self.assertEqual((found["config_release"], found["current"]["commit"]), (OLD, REV))
        self.assertEqual(found["current"]["local_plan_sha256"], hashlib.sha256(
            (host.RUNTIME / found["current"]["attempt_name"] / "intent.json").read_bytes()).hexdigest())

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
        request = reviewed_packet(REV, "2"*64)
        for base in (0, -1, 65533, True, "8080", 8080, 18880, 28880):
            with self.subTest(base=base):
                if base not in (8080, 18880, 28880):
                    with self.assertRaisesRegex(RuntimeError, "base port"):
                        host.api_ports(base)
                with self.assertRaisesRegex(RuntimeError, "new reviewed sidecar seats only"):
                    host.initialize(REV, "2"*64, "cutover-" + "1"*32, DIGESTS, base_port=base, commission=request)
        self.command.assert_not_called()

    def test_vacant_seats_still_require_unused_torii_ports(self):
        self.bind.side_effect = [None, None, None, OSError("in use")]
        with self.assertRaisesRegex(RuntimeError, "127.0.0.1:25883"):
            self.inspect()
        self.assertEqual([call.args[0] for call in self.bind.call_args_list],
                         [("127.0.0.1", p) for p in PORTS])

    def test_vacant_seats_require_the_peer_listeners_too(self):
        self.bind.side_effect = [None] * 6 + [OSError("in use")]
        with self.assertRaisesRegex(RuntimeError, "P2P cannot bind 127.0.0.1:25339"):
            host.check_free_ports(PORTS, 25337)

    def test_native_service_adoption_reads_public_bindings_only(self):
        self.install()
        record = self.inspect()["deployment"]
        self.assertEqual(record["config_filename"], "config.toml")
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
             patch.object(host.guest, "require_inrou_label") as label, \
             patch.object(host.guest, "systemd", side_effect=state):
            self.assertTrue(host.verify_running(NETWORK, PORTS, RENDERER, OLD, DIGESTS)["verified"])
            self.assertEqual(probe.call_count, 4)
            self.assertEqual([call.args for call in label.call_args_list],
                             [(role, i + 1, OLD, None) for i, role in enumerate(host.ROLES)])
            label.side_effect = RuntimeError("runs under AppArmor label 'unconfined'")
            with self.assertRaisesRegex(RuntimeError, "unconfined"):
                host.verify_running(NETWORK, PORTS, RENDERER, OLD, DIGESTS)
            label.side_effect = None
            with self.assertRaisesRegex(RuntimeError, "installed attachment_sanitizer"):
                host.verify_running(NETWORK, PORTS, RENDERER, OLD, dict(DIGESTS, attachment_sanitizer="0"*64))

    def test_fresh_requires_exact_verified_import_before_running_kagami(self):
        operation = "cutover-"+"1"*32
        directory = host.RUNTIME / f"release-import-{REV}-{'2'*64}"
        directory.mkdir(mode=0o700)
        (directory / "completed.json").write_text("{}")
        request = reviewed_packet(REV, "2"*64)
        with patch.object(host.guest, "require_ovh_host"):
            with self.assertRaisesRegex(RuntimeError, "new reviewed sidecar seats only"):
                host.initialize(REV, "2"*64, operation, DIGESTS)
            self.assertFalse((host.RUNTIME / operation).exists())
            for index, (digests, reason) in enumerate((({}, "incomplete"), (dict(DIGESTS, iroha="0"*64), "changed")), 1):
                operation = "cutover-" + str(index)*32
                with self.assertRaisesRegex(RuntimeError, reason):
                    host.initialize(REV, "2"*64, operation, digests, commission=request)
                self.assertEqual([path.name for path in (host.RUNTIME / operation).iterdir()], ["deployment.log"])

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
        with self.assertRaisesRegex(RuntimeError, "new reviewed sidecar seats only"):
            host.initialize(REV, "2"*64, operation, DIGESTS, decision, commission=reviewed_packet(REV, "2"*64))
        self.command.assert_not_called()
        self.assertFalse((host.RUNTIME / operation).exists())

    def test_replacement_captures_history_then_applies_and_verifies_the_archive(self):
        import taira_deploy_genesis as generator
        import taira_deploy_reset as reset

        replacement = dict(network_id=NETWORK, sccp_operator=OPERATOR, commit=REV)
        with patch.object(generator, "prepare_genesis") as prepare, patch.object(reset, "deploy_reset") as apply, \
             patch.object(host, "approved_predecessor") as approved:
            for request in (None, reviewed_packet(REV, "2"*64)):
                for given in (replacement, dict(replacement, network_id=host.guest.REPLACEABLE_TAIRA), {}):
                    with self.assertRaisesRegex(RuntimeError, "new reviewed sidecar seats only"):
                        host.initialize(REV, "2"*64, "cutover-" + "1"*32, DIGESTS, replacement=given, commission=request)
            for call in (prepare, apply, approved, self.command, self.before):
                call.assert_not_called()
        self.assertEqual([path.name for path in host.RUNTIME.iterdir()], ["authority"])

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
        request = reviewed_packet(REV, "2"*64)
        selection = json.loads(request["raw"])
        replies = lambda: [REV.encode() + b"\n", b""] + [b"not-found\n"] * 12
        self.command.side_effect = replies()
        for name in host.CATALOG_UNITS:   # The older validators keep running beside the new ones.
            (host.UNITS / name).touch()
        with patch.object(host.guest, "require_ovh_host"), patch.object(sys, "path", sys.path.copy()), \
             contextlib.chdir(self.root), patch.object(reset, "check_vacant") as check, \
             patch.object(reset, "check_vote_carriers"), \
             patch.object(reset, "check_programs") as options, \
             patch.object(host.subprocess, "run") as run, \
             patch.object(generator, "prepare_genesis", return_value=genesis) as prepare, \
             patch.object(reset, "deploy_reset", return_value=dict(public, inventory="private")) as apply:
            self.assertEqual(host.initialize(REV, "2"*64, operation, DIGESTS, commission=request), public)
            self.assertEqual(Path.cwd(), source)
            self.assertEqual(sys.path[0], str(source / "scripts"))
            check.assert_called_once_with(host.RUNTIME / "authority", PORTS, selection)
            options.assert_called_once_with(bins)
            self.assertEqual(run.call_args.args[0], [
                bins / "iroha", "taira", "public-reset", "source-manifest", "--source-root", source])
            self.assertEqual(run.call_args.kwargs["stdout"].name, str(manifest))
            prepare.assert_called_once_with(
                output, bins, REV, Path("/data/taira-kusd/private/runtime/taira-inrou-canary"), manifest,
                base_port=25880, sccp_operator=dual.edge.OPERATOR, public_origins=(
                    "https://kusd-1.sorafs.taira.sora.org:9445/", "https://kusd-2.sorafs.taira.sora.org:9445/",
                    "https://kusd-3.sorafs.taira.sora.org:9445/", "https://kusd-4.sorafs.taira.sora.org:9445/"))
            self.assertEqual([call.args[0] for call in self.bind.call_args_list],
                             [("127.0.0.1", p) for p in (*range(25880, 25884), *range(25337, 25341))] * 2)
            apply.assert_called_once_with(output, bins, REV, genesis, manifest, host.RUNTIME / "authority", apply=True,
                                          selection=selection, prior={"prior": 1}, commission=request)
            self.assertEqual([call.args for call in self.recheck.call_args_list], [(request, REV, "2"*64, {"prior": 1})] * 2)
            # Too late for the hours of the one-time keys. No check starts, and nothing is left behind.
            last = selection["expires_at"] - dual.FOUNDING_TIME
            self.clock.return_value = last + 1
            self.command.side_effect = replies()
            self.before.reset_mock()
            with self.assertRaisesRegex(ValueError, "a founding needs 360 minutes"):
                host.initialize(REV, "2"*64, "cutover-" + "6"*32, DIGESTS, commission=request)
            self.before.assert_not_called()
            self.assertFalse((host.RUNTIME / ("cutover-" + "6"*32)).exists())
            prepare.assert_called_once()
            # The checks that follow the hours need the review itself to be current, and no more.
            self.clock.return_value = last
            self.command.side_effect = replies()
            prepare.side_effect = lambda *_, **__: setattr(self.clock, "return_value", selection["expires_at"]) or genesis
            self.assertEqual(host.initialize(REV, "2"*64, "cutover-" + "6"*32, DIGESTS, commission=request), public)
            prepare.side_effect = None
            self.clock.return_value = 104
            # Never project away evidence that this was actually a replacement.
            self.command.side_effect = replies()
            apply.return_value = dict(public, previous_network_id=NEXT)
            with self.assertRaisesRegex(RuntimeError, "did not prove full Taira deployment"):
                host.initialize(REV, "2"*64, "cutover-" + "3"*32, DIGESTS, commission=request)
            # A listener may appear while the genesis is made.
            self.command.side_effect = replies()
            prepare.side_effect = lambda *_, **__: setattr(self.bind, "side_effect", OSError("in use")) or genesis
            apply.reset_mock()
            with self.assertRaisesRegex(RuntimeError, "127.0.0.1:25880"):
                host.initialize(REV, "2"*64, "cutover-" + "4"*32, DIGESTS, commission=request)
            apply.assert_not_called()
            self.bind.side_effect = None
            self.command.side_effect = replies()
            prepare.side_effect = lambda *a, **kw: host.unit_path(host.ROLES[0]).touch() or genesis
            with self.assertRaisesRegex(RuntimeError, "retained state or a unit"):
                host.initialize(REV, "2"*64, "cutover-" + "5"*32, DIGESTS, commission=request)
            apply.assert_not_called()



if __name__ == "__main__":
    unittest.main()
