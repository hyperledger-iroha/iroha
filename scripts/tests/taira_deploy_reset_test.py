"""Fresh genesis orchestration with isolated local units and simulated native CLI reports."""
from __future__ import annotations

import contextlib
import copy
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import taira_deploy_genesis as generator
import taira_deploy_reset as reset
import taira_kusd_commission as dual
import taira_retry as native
from taira_constants import GENESIS_HASH, NETWORK_ID
from tests.taira_kusd import test_custody as projection

REAL_RUN = subprocess.run


def put(path, value, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    data = value if isinstance(value, bytes) else json.dumps(value).encode()
    path.write_bytes(data)
    path.chmod(mode)
    return hashlib.sha256(data).hexdigest()


class ResetTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        for name, value in dict(RUNTIME=root, SERVICE=root / "srv", STATE=root / "state",
                                GUARDS=root / "state/guards", UNITS=root / "units",
                                PROC=root / "proc", OWNER=os.geteuid()).items():
            self.enterContext(patch.object(reset, name, value))
        # The real native receipt reader requires uid 0 on the deployment host.
        read = native.public_record
        def local(path, *args, **kwargs):
            if kwargs.get("owner") == 0:
                kwargs["owner"] = os.geteuid()
            return read(path, *args, **kwargs)
        self.enterContext(patch.object(native, "public_record", side_effect=local))
        reset.UNITS.mkdir()
        self.custody = root / "authority"
        self.output = root / "run"
        self.output.mkdir(mode=0o700)
        self.commit = "a" * 40
        self.bins = root / f"release-import-{self.commit}-{'b' * 64}/artifacts/bin"
        put(self.bins.parents[1] / "source/source/configs/soranexus/taira/inrou-ovh.apparmor.in", b"profile")
        self.profile = self.enterContext(patch.object(reset.guest, "install_inrou_profile"))
        self.label = self.enterContext(patch.object(reset.guest, "require_inrou_label"))
        self.enterContext(patch.object(reset.guest, "systemd",
            side_effect=lambda unit: {"MainPID": str(2000 + int(unit.removesuffix(".service")[-1]))}))
        self.manifest = self.output / "source-manifest.json"
        self.genesis = {
            "network_id": "checked-network", "genesis_hash": "new-genesis",
            "qualification_scope": "full_inrou", "public_inputs": str(self.output / "public-inputs"),
            "validator_clients_file": str(self.output / "clients/validator-clients.json"),
            "faucet_policy": str(self.output / "clients/faucet-policy.json"),
            "validator_clients": [str(self.output / f"clients/{i}") for i in range(4)],
            "validator_configs": [str(self.output / f"config/{i}") for i in range(4)],
            "runtime_client": str(self.output / "clients/runtime"),
            "operator_key": str(self.output / "operator.key"),
            "onboarding_token": str(self.output / "network/runtime/onboarding.token"),
            "inrou_stage": str(self.output / "inrou-stage"), "initial_units": [],
            "seats": [dict(validator=role, source_path=str(self.output / f"pq/{role}/pq-finality"), pins_sha256="7"*64,
                           enrollment_sha256=f"{i}"*64) for i, role in enumerate(reset.ROLES)],
        }
        put(self.output / "public-inputs/public-inputs.json",
            dict(network_id="checked-network", genesis_hash="new-genesis", canary_public_key="key",
                 canary_onboarding_request={"permissions": []}), 0o644)
        put(Path(self.genesis["validator_clients_file"]),
            [dict(slug=slug, probe_origin=f"http://127.0.0.1:{dual.PORTS[i]}/")
             for i, slug in enumerate(reset.ROLES)])
        put(Path(self.genesis["faucet_policy"]), {"amount": "25"})
        for name in ("known_hosts", "owner-signing-key", "id_ed25519"):
            put(self.custody / name, b"private-test-placeholder")
        trusted = put(self.custody / "trusted-public-key.json", {"public_key": "operator"})
        capability = projection.fixture()
        hosts, claims = capability["captured_hosts"], capability["incumbent"]["claims"]
        guest, edge = hosts["validator_guest"], hosts["native_edge"]
        self.enterContext(patch.object(dual.edge, "GUEST", str(reset.GUARDS)))
        guest["custody_root"] = str(reset.GUARDS)
        for row in (edge, claims):
            row.update(owner_uid=os.geteuid(), owner_gid=os.getegid())
        for row in (claims["master"], claims["dispatcher"]["file"]["identity"], claims["native_guard"]["file"]["identity"],
                    *(claims["owned_publication"][key]["file"]["identity"] for key in ("publication", "journal"))):
            row["uid"] = os.geteuid()
        claims["next_genesis_hash"] = "prior-genesis"
        for i, slug in enumerate(reset.ROLES):
            service, state = reset.SERVICE / slug, reset.STATE / slug
            service.mkdir(mode=0o755, parents=True)
            state.mkdir(mode=0o700, parents=True)
            digest = put(reset.GUARDS / slug / "guard.json", dict(
                schema="iroha.taira.public-reset.host-guard.v1", host_slug=slug, service_root=str(service),
                state_root=str(state), dispatcher_path=guest["dispatcher_path"],
                dispatcher_sha256=guest["dispatcher_sha256"], trusted_key_sha256=trusted,
                upload_parent=str(service / ".public-reset-upload-v1")))
            if not i:
                guest["guard_sha256"] = digest
            unit = self.output / "units-initial" / slug.replace("taira-validator-", "taira-kusd-validator-")
            unit = unit.with_name(unit.name + ".service")
            put(unit, f"public unit {slug}".encode(), 0o644)
            self.genesis["initial_units"].append(str(unit))
        put(self.custody / "native-edge-capability.json", capability)
        # The dedicated 9445 include replaces the main public route.
        self.enterContext(patch.object(dual, "AUTHORITY", self.custody))
        self.enterContext(patch.object(dual.edge, "PUBLICATION", str(root / "edge/taira-kusd.conf")))
        live = self.route()
        self.commission = {"raw": b"fixture", "digest": "9" * 64}
        self.prior = {"prior": 1}
        self.selection = dict(expires_at=2**40, observation={"plan": {"build_receipt_sha256": "b" * 64}},
            edge=dict(projection.PINS, rendered_sha256=hashlib.sha256(live).hexdigest()),
            capability_sha256=self.pin())
        # Packet, neighbour census and capacity have their own tests in tests/taira_kusd.
        self.steps = []
        self.neighbour = []
        self.enterContext(patch.object(dual, "packet", side_effect=self.packet))
        self.enterContext(patch.object(dual, "recheck", side_effect=self.recheck))
        self.enterContext(patch.object(dual, "staged", side_effect=self.staged))
        self.commands = []
        self.failure = None
        self.tamper = lambda assembled: None
        self.reloads = 0
        self.busy = None
        self.deployment = None
        self.enterContext(patch.object(reset, "tell_vote_carriers", side_effect=lambda number: self.steps.append(number)))
        self.enterContext(patch.object(reset, "check_vote_carriers", side_effect=lambda: self.steps.append("votes")))
        self.enterContext(patch.object(native, "run_native", side_effect=self.command))
        self.enterContext(patch.object(native, "authorize_native", side_effect=self.authorize))
        self.enterContext(patch.object(subprocess, "run", side_effect=self.systemctl))

    def systemctl(self, args, **kwargs):
        self.assertEqual(args[0], reset.SYSTEMCTL)
        if args[1] == "daemon-reload":
            self.reloads += 1
            return
        self.assertEqual(args[1], "show")
        path = reset.UNITS / args[-1]
        active = self.busy == path.name
        state = dict(LoadState="loaded" if path.exists() else "not-found",
                     FragmentPath=str(path) if path.exists() else "", DropInPaths="",
                     ActiveState="active" if active else "inactive", SubState="dead",
                     MainPID="0", ControlPID="0", Job="", ControlGroup="")
        return subprocess.CompletedProcess(args, 0 if path.exists() else 4,
                                           stdout="".join(f"{k}={v}\n" for k, v in state.items()))

    def packet(self, *args):
        self.assertEqual(args, (self.commission, self.commit, "b" * 64))
        return copy.deepcopy(self.selection)

    def recheck(self, *args):
        self.assertEqual(args, (self.commission, self.commit, "b" * 64, self.prior))
        self.steps.append("recheck")
        if self.neighbour and self.neighbour.pop(0):
            raise ValueError("incumbent changed during first installation")

    def staged(self, *args):
        self.assertEqual(args, (self.selection, self.assembled, self.genesis["inrou_stage"], self.bins, self.commit))
        self.steps.append("staged")
        return {"fixture": True}

    def pin(self):
        return hashlib.sha256((self.custody / "native-edge-capability.json").read_bytes()).hexdigest()

    def authorize(self, cli, assembly, local, plan, log):
        self.assertEqual(local, self.local)
        self.assertEqual(plan["signing_key"], self.custody / "owner-signing-key")
        if self.deployment is None:
            self.assertFalse(any(reset.UNITS.iterdir()))
        else:
            self.assertEqual(reset.guest.REPLACEABLE_TAIRA, self.deployment["network_id"])
            self.assertEqual(self.installed_units, {p: p.read_bytes() for p in reset.UNITS.iterdir()})
        if self.failure == "drift":
            if self.deployment is None:
                put(reset.STATE / reset.ROLES[-1] / "blocks", b"existing ledger")
            else:
                first = self.intent["validators"][0]["initial_state"]["value"]
                put(Path(first["artifacts"][1]["path"]), b"changed")
        self.commands.append("authorize")
        self.steps.append("authorize")
        put(assembly / "authorization.json", {"claims": {"issued_at_unix_ms": int(reset.time.time() * 1000)}})

    def command(self, args, directory, *, phase, **kwargs):
        self.commands.append(phase)
        self.steps.append(phase)
        self.assertEqual(args[:4], [self.bins / "iroha", "taira", "public-reset", phase])
        self.assertNotIn(str(self.custody / "owner-signing-key"), list(map(str, args)))
        if phase == "assemble":
            self.local = args[6:-2]
            self.intent = json.loads(args[args.index("--intent") + 1].read_text())
            self.assembled = copy.deepcopy(self.intent)
            self.assembled.update(next_genesis_hash="new-genesis", operator_public_key="ed0120" + "A"*64,
                                  inrou_stage_tree_sha256="1"*64, inrou_canary={"stage_tree_sha256": "1"*64},
                                  beacon_bootstrap=None, pq_bootstrap=dict(seats=copy.deepcopy(self.genesis["seats"])))
            self.tamper(self.assembled)
            self.assembled["revision"]["commit"] = self.commit
            for row in self.assembled["validators"]:
                artifact = row["artifacts"][-1]
                digest = hashlib.sha256(Path(artifact["local_path"]).read_bytes()).hexdigest()
                row["systemd_unit_sha256"] = artifact["sha256"] = digest
            if self.failure == "occupied":
                self.assembled["validators"][1]["initial_state"]["state"] = "admitted_release"
            if self.failure == "vacant":
                self.assembled["validators"][1]["initial_state"] = {"state": "vacant", "value": None}
            self.sha = put(args[-1], self.assembled)
        elif phase == "preflight":
            self.assertEqual(len(list(reset.UNITS.iterdir())), 4)
            self.assertNotIn("--onboarding-token", args)
            put(directory / "stdout", dict(schema="iroha.taira.public-reset.report.v1",
                command=phase, status="ok", qualification_scope="full_inrou",
                deployment_id=self.intent["deployment_id"], revision=self.commit,
                inventory_sha256=self.sha, authorization_sha256="f"*64))
            if self.failure == "replaced":
                path = next(reset.UNITS.iterdir())
                replacement = self.output / "foreign"
                put(replacement, b"foreign", 0o644)
                replacement.replace(path)
                raise RuntimeError("preflight failed")
        elif phase == "apply":
            self.assertTrue((self.output / "apply-started.json").is_file())
            self.assertEqual(kwargs["journal_path"], reset.RUNTIME / "journal-v1" /
                             (self.intent["deployment_id"] + ".journal.json"))
            self.assertIn("--inrou-stage-dir", args)
            self.assertNotIn("--pq-seat", args)
            if self.failure != "missing":
                receipt = dict(schema="iroha.taira.public-reset.journal.v1",
                    deployment_id=self.intent["deployment_id"], qualification_scope="full_inrou",
                    inventory_sha256=self.sha, authorization_sha256="f"*64,
                    authorization_nonce=self.intent["authorization_nonce"], status="completed",
                    phase="completed", next_step=14, recovery_intent=None,
                    touched_validators=list(reset.ROLES), edge_touched=True, edge_rollback_complete=False,
                    rollback_next_validator=0, failure_summary="", rollback_failures=[])
                journal = reset.RUNTIME / "journal-v1"
                put(journal / "completed" / ("f"*64 + ".json"), receipt)
                put(journal / "deployment-proven" / ("f"*64 + ".json"),
                    dict(receipt, status="sealing", phase="seal", next_step=12))
        if phase == self.failure:
            raise RuntimeError(f"{phase} failed")

    def deploy(self, apply=True):
        return reset.deploy_reset(self.output, self.bins, self.commit, self.genesis,
                                  self.manifest, self.custody, apply=apply, deployment=self.deployment,
                                  selection=copy.deepcopy(self.selection), prior=self.prior, commission=self.commission)

    def refused(self):
        """No existing network can be previewed or replaced."""
        def files():
            return {str(p): (p.lstat().st_mode, p.lstat().st_ino, p.read_bytes() if p.is_file() else None)
                    for p in reset.RUNTIME.rglob("*")}
        before = files()
        for apply in (False, True):
            with self.assertRaisesRegex(RuntimeError, "new isolated vacant seats only"):
                self.deploy(apply)
        self.assertEqual((self.commands, self.steps, self.reloads), ([], [], 0))
        self.assertEqual(files(), before)

    def route(self, live=None, *, custody=None, captured=None):
        """Publish the dedicated 9445 include, its captured digest and the custody copy."""
        if live is None:
            live = b"".join(b"upstream taira_peer_%d_upstream {\n  server 127.0.0.1:%d;\n  keepalive 16;\n}\n"
                            % (i, port) for i, port in enumerate(dual.PORTS))
            live += b"server {\n  listen 9445 ssl;\n  server_name taira.sora.org;\n}\n"
        path = Path(dual.edge.PUBLICATION)
        digest = put(path, live, 0o644)
        put(self.custody / "taira.conf", live if custody is None else custody, 0o640)
        cap = self.custody / "native-edge-capability.json"
        capability = json.loads(cap.read_text())
        claims = capability["incumbent"]["claims"]
        claims["owned_publication"]["publication"].update(sha256=captured or digest)
        claims["owned_publication"]["publication"]["file"]["path"] = str(path)
        claims["release"]["config_sha256"] = captured or digest
        put(cap, capability)
        return live

    def occupied(self, *, updated=False, version="v2"):
        """Materialize the observed and routine-update predecessor layouts."""
        cap = self.custody / "native-edge-capability.json"
        capability = json.loads(cap.read_text())
        capability["incumbent"]["claims"]["next_genesis_hash"] = GENESIS_HASH
        put(cap, capability)
        self.route()
        config = "1" * 40
        commit = "2" * 40 if updated else config
        attempt = "update-" + "3" * 32
        update_bin = reset.RUNTIME / f"release-{commit}-{attempt}/bin/iroha3d_taira"
        name = "beacon.toml" if version == "v2" else "config.toml"
        journal = ("storage/blocks/canonical/blocks.hashes" if version == "v2"
                   else "storage/kura/blocks/canonical/blocks.hashes")
        deployment = self.deployment = dict(
            schema=f"taira.runtime-deployment.{version}", config_release=config,
            provider="ovh", runtime_root=str(reset.RUNTIME), roles=list(reset.ROLES),
            state_root=str(reset.STATE), config_root=str(reset.SERVICE), network_id=NETWORK_ID,
            ports=[8080, 8081, 8082, 8083], replay_floor=17, public_origin="https://taira.sora.org")
        if version == "v2":
            deployment.update(config_filename=name, kura_hash_journal=journal)
        daemons, units, self.processes = {}, [], {}
        binary = b"x" * 1_000_001
        for i, slug in enumerate(reset.ROLES):
            root = reset.SERVICE / slug
            release = root / "releases" / config
            (root / "current").symlink_to(release)
            daemon = update_bin if updated else release / "bin/iroha3d_taira"
            command = str(daemon if updated else root / "current/bin/iroha3d_taira")
            digest = put(daemon, binary, 0o755)
            daemons[slug] = dict(sha256=digest, size=len(binary), command=command, resolved=str(daemon))
            put(release / "config" / name, b"private-test-placeholder")
            put(release / "genesis/genesis.json", b"old-wire", 0o644)
            put(release / "genesis/genesis.sha256", (GENESIS_HASH + "\n").encode(), 0o644)
            put(reset.STATE / slug / journal, b"old ledger")
            cmd = [command, "--config", str(root / "current/config" / name), "--sora"]
            unit = reset.UNITS / (slug.replace("taira-validator-", "taira-kusd-validator-") + ".service")
            body = "ExecStart=/usr/bin/python3 -c " + json.dumps("cmd = " + repr(cmd))
            units.append(dict(role=slug, after_sha256=put(unit, body.encode(), 0o644)))
            pid = str(1000+i)
            self.processes[unit.name] = dict(ActiveState="active", SubState="running",
                                             ControlPID="0", MainPID=pid)
            if not updated and i == 0:
                cmd.append("--sumeragi-assert-fresh-key")
            put(reset.PROC / pid / "cmdline", ("\0".join(cmd) + "\0").encode())
            (reset.PROC / pid / "exe").symlink_to(daemon)
        if updated:
            artifacts = [dict(name=name, package=package, sha256=digest, size=len(binary))
                         for name, package in reset.guest.UPDATE_BINARIES]
            plan = dict(schema=f"taira.daemon-update.plan.{version}", operation=attempt, commit=commit,
                        deployment=deployment, network_id=NETWORK_ID, artifacts=artifacts, units=units,
                        guest_sha256=digest, runner_sha256=digest, renderer_sha256=digest,
                        capacity_sha256=digest, retained_predecessor={}, secret_contents_read=False,
                        transaction_submission=False, python_transaction_submission=False)
            self.receipt = reset.RUNTIME / attempt / "result.json"
            pin = put(self.receipt.parent / "intent.json", plan)
            done = dict(schema=f"taira.daemon-update.result.{version}", commit=commit, network_id=NETWORK_ID,
                        runtime_update_complete=True, state_preserved=True)
            put(self.receipt, done)
            deployment["current"] = dict(attempt_name=attempt,
                daemon=str(update_bin), commit=commit, plan_schema=plan["schema"],
                result_schema=done["schema"], local_plan_sha256=pin)
            if version == "v2":
                deployment["current"]["kind"] = "completed-update"
        else:
            deployment["current"] = dict(kind="observed-installation", commit=config, daemons=daemons)
        self.installed_units = {p: p.read_bytes() for p in reset.UNITS.iterdir()}
        self.enterContext(patch.object(reset.guest, "systemd", side_effect=self.processes.__getitem__))
        self.enterContext(patch.object(reset.guest, "native_digest",
            side_effect=lambda path: hashlib.sha256(path.read_bytes()).hexdigest()))
        self.probe = self.enterContext(patch.object(reset.guest, "public_identity"))
        for name in ("NETWORK", "ROLES", "PORTS"):
            self.enterContext(patch.object(reset.guest, name, None, create=True))

    def test_observed_running_predecessor_can_only_be_previewed(self):
        self.occupied()
        self.refused()

    def test_updated_daemon_keeps_distinct_configuration_and_unit_provenance(self):
        self.occupied(updated=True)
        self.refused()

    def test_occupied_refuses_mismatched_network_or_incomplete_routine_update(self):
        self.occupied(updated=True)
        cap = self.custody / "native-edge-capability.json"
        raw = cap.read_bytes()
        put(cap, raw.replace(GENESIS_HASH.encode(), b"1" * 64))
        self.refused()
        put(cap, raw)
        put(self.receipt, dict(json.loads(self.receipt.read_text()), state_preserved=False))
        self.refused()

    def test_existing_v1_completed_update_uses_its_canonical_paths(self):
        self.occupied(updated=True, version="v1")
        self.refused()

    def test_occupied_never_downgrades_a_stopped_or_changed_seat_to_vacant(self):
        self.occupied()
        next(iter(self.processes.values()))["ActiveState"] = "failed"
        self.refused()
        # Without the deployment record the same seats are not taken for vacant ones either.
        self.deployment = None
        self.selection["capability_sha256"] = self.pin()
        with self.assertRaisesRegex(RuntimeError, "has existing state"):
            self.deploy()
        self.assertFalse(self.commands)

    def test_occupied_signs_only_the_state_directory_that_stays_in_place(self):
        self.occupied()
        self.refused()

    def test_occupied_requires_exact_prior_genesis_and_an_unused_candidate_release(self):
        self.occupied()
        (reset.SERVICE / reset.ROLES[-1] / "releases" / self.commit).mkdir()
        self.refused()

    def test_updated_receipt_and_role_digests_are_pinned_before_preview(self):
        self.occupied(updated=True)
        unit = next(iter(self.installed_units))
        put(unit, self.installed_units[unit] + b"\n", 0o644)
        self.refused()

    def test_occupied_cannot_be_previewed_as_vacant(self):
        self.occupied()
        self.failure = "vacant"
        self.refused()

    def test_occupied_apply_stops_before_assembly_or_authorization(self):
        self.occupied()
        self.refused()
        self.assertFalse((self.output / "assembly").exists())

    def test_owner_exception_hands_the_live_predecessor_to_the_native_coordinator(self):
        self.occupied(updated=True)
        self.enterContext(patch.object(reset.guest, "REPLACEABLE_TAIRA", NETWORK_ID))
        self.refused()
        self.label.assert_not_called()

    def test_no_deployment_can_take_the_main_public_name(self):
        live = self.route()
        approved = self.selection["edge"]["rendered_sha256"]
        self.assertEqual(hashlib.sha256(live).hexdigest(), approved)
        main = live.replace(b"listen 9445 ssl", b"listen 443 ssl")
        other = "differs from approved independent first publication"
        for name, arguments, message in (
            ("live route takes the main public port", dict(live=main), other),
            ("one seat serves another network", dict(live=live.replace(b":25883;", b":18883;")), other),
            ("one seat is missing", dict(live=live.replace(b"  server 127.0.0.1:25883;\n", b"")), other),
            ("an extra upstream", dict(live=live + b"upstream other {\n  server 127.0.0.1:9000;\n}\n"), other),
            ("a direct pass to a seat", dict(live=live + b"location / { proxy_pass http://[::1]:25881; }\n"), other),
            ("the live route changed after the capture", dict(live=main, custody=live, captured=approved), "digest differs"),
            ("custody would move the name", dict(live=live, custody=main), "digest differs"),
            ("custody differs in one byte", dict(live=live, custody=live + b"\n"), "digest differs"),
            ("the capture is stale", dict(live=live, captured="0" * 64), other),
        ):
            for pinned in (True, False):
                with self.subTest(name, pinned=pinned), self.assertRaisesRegex(
                        (RuntimeError, ValueError), message if pinned else "digest differs"):
                    self.route(**arguments)
                    if pinned:   # Even a capability that the review would name does not admit another include.
                        self.selection["capability_sha256"] = self.pin()
                    else:
                        self.selection["capability_sha256"] = "7" * 64
                    self.deploy()
        self.assertEqual(self.commands, [])
        self.assertFalse((self.output / "assembly").exists())
        self.assertFalse(any(reset.UNITS.iterdir()))
        self.route(live)
        self.selection["capability_sha256"] = self.pin()
        self.assertTrue(self.deploy()["completed"])

    def test_owner_exception_stops_on_drift_or_preflight_without_touching_units(self):
        self.occupied()
        self.enterContext(patch.object(reset.guest, "REPLACEABLE_TAIRA", NETWORK_ID))
        self.failure = "drift"
        self.refused()

    def test_new_ledger_after_authorization_aborts_before_preflight(self):
        self.failure = "drift"
        with self.assertRaisesRegex(RuntimeError, "has existing state"):
            self.deploy()
        self.assertEqual(self.commands, ["assemble", "authorize"])
        self.assertFalse(any(reset.UNITS.iterdir()))
        self.assertEqual((reset.STATE / reset.ROLES[-1] / "blocks").read_bytes(), b"existing ledger")

    def test_first_install_assembles_all_artifacts_and_requires_native_proof(self):
        report = self.deploy()
        self.assertTrue(report["completed"])
        self.assertEqual(report["network_id"], "checked-network")
        self.assertEqual([call.args for call in self.label.call_args_list],
                         [(role, 2001 + i, self.commit) for i, role in enumerate(reset.ROLES)])
        self.assertEqual(self.commands, ["assemble", "authorize", "preflight", "apply"])
        self.assertEqual(self.steps, ["assemble", "staged", "recheck", "checked-network", "authorize", "recheck",
                                      "preflight", "votes", "apply"])
        self.assertEqual({p.name for p in reset.UNITS.iterdir()}, {f"taira-kusd-validator-{i}.service" for i in range(1, 5)})
        self.assertEqual(self.reloads, 1)
        self.assertEqual(self.intent["qualification_scope"], "full_inrou")
        self.assertEqual(self.intent["fee_intent"],
                         dict(payer="authority", sponsor_program=None, sponsor_program_revision=None))
        self.assertRegex(self.intent["authorization_nonce"], "^[0-9a-f]{32}$")
        self.assertEqual(self.intent["previous_genesis_hash"], "prior-genesis")
        self.assertEqual(self.intent["edge"]["initial_state"]["state"], "admitted_release")
        # Native execution_lifetime_for_host_identities budgets one physical validator host.
        installs = (len(self.intent["validators"][0]["artifacts"]) + 3) * 4 + 2
        counts = dict(install=installs, stop=4, reset=4, preseed=2, start=4, edge=10,
                      convergence=6, canary=37, restart=4, cleanup=5, rollback=5)
        budget = sum(self.intent["timeouts"][name + "_secs"] * count
                     for name, count in counts.items())
        self.assertLessEqual(budget + 900 + 300, 12 * 3600)
        for row in self.intent["validators"]:
            self.assertEqual(row["initial_state"], {"state": "vacant", "value": None})
            self.assertEqual([a["role"] for a in row["artifacts"]],
                [*native.BINARY_ROLES, "config", "genesis", "genesis_hash", "validator_unit"])
            self.assertEqual([a["local_path"] for a in row["artifacts"][:9]],
                             [str(self.bins / name) for name in native.BINARY_ROLES.values()])
        self.assertNotIn("private-test-placeholder", json.dumps(self.intent))

    def test_changed_neighbour_or_expired_review_stops_before_the_next_step(self):
        """A changed neighbour or an expired review stops the run, and nothing is installed."""
        for number, (move, expected, steps) in enumerate((
            (lambda: self.neighbour.extend([True]), "incumbent changed", ["assemble", "staged", "recheck"]),
            (lambda: self.neighbour.extend([False, True]), "incumbent changed",
             ["assemble", "staged", "recheck", "checked-network", "authorize", "recheck"]),
            (lambda: self.selection.update(expires_at=1), "cannot begin installation",
             ["assemble", "staged", "recheck", "checked-network"]),
        )):
            with self.subTest(number):
                self.steps.clear()
                shutil.rmtree(self.output / "assembly", ignore_errors=True)
                shutil.rmtree(self.output / "native", ignore_errors=True)
                (self.output / "authorization-started.json").unlink(missing_ok=True)
                move()
                with self.assertRaisesRegex(ValueError, expected):
                    self.deploy()
                self.assertEqual(self.steps, steps)
                self.assertFalse(any(reset.UNITS.iterdir()))
                self.assertFalse((self.output / "apply-started.json").exists())
        self.profile.assert_not_called()

    def test_only_the_reviewed_packet_itself_is_installed(self):
        """Another packet in the place of the reviewed one is refused before the first step."""
        with patch.object(dual, "packet", return_value=dict(self.selection, expires_at=1)), \
                self.assertRaisesRegex(RuntimeError, "wrong commissioning request"):
            self.deploy()
        self.assertEqual(self.steps, [])

    def test_unconfined_validator_fails_the_install_without_undoing_it(self):
        self.label.side_effect = [None, RuntimeError("taira-validator-2 runs under AppArmor label 'unconfined'")]
        with self.assertRaisesRegex(RuntimeError, "taira-validator-2 .*unconfined"):
            self.deploy()
        self.assertEqual(self.commands, ["assemble", "authorize", "preflight", "apply"])
        self.assertEqual(len(list(reset.UNITS.iterdir())), 4)

    def test_preview_never_signs_or_provisions(self):
        self.assertFalse(self.deploy(False)["completed"])
        self.assertEqual(self.commands, ["assemble"])
        self.assertFalse(any(reset.UNITS.iterdir()))
        self.assertFalse((reset.RUNTIME / "journal-v1").exists())
        self.label.assert_not_called()
        self.assertIn("--inrou-stage-dir", self.local)

    def test_the_installer_gets_the_four_seats_in_order_before_and_at_the_signature(self):
        self.assertTrue(self.deploy()["completed"])
        # `authorize` compares its own list with this one.
        seats = [self.local[i + 1] for i, word in enumerate(self.local) if word == "--pq-seat"]
        self.assertEqual(seats, [str(self.output / f"pq/{role}/pq-finality") for role in reset.ROLES])
        self.assertFalse([word for word in map(str, self.local) if "beacon" in word])

    def test_an_assembly_with_other_keys_is_never_signed(self):
        def seats(value): return value["pq_bootstrap"]["seats"]
        for number, tamper in enumerate((
                lambda v: seats(v)[3].update(pins_sha256="8"*64), lambda v: seats(v)[0].update(enrollment_sha256="8"*64),
                lambda v: seats(v)[1].update(source_path="/other"), lambda v: seats(v).reverse(), lambda v: seats(v).pop(),
                lambda v: v.update(beacon_bootstrap={"final_units": []}))):
            for name in ("assembly", "native"):
                shutil.rmtree(self.output / name, ignore_errors=True)
            self.tamper, self.commands = tamper, []
            with self.subTest(number), self.assertRaisesRegex(RuntimeError, "other keys of the validators"):
                self.deploy()
            self.assertEqual(self.commands, ["assemble"])

    def test_a_release_without_an_option_is_refused_before_the_founding(self):
        """The options after the one-time keys must not fail hours later. The fixture knows only what stands in its list."""
        account = '{"i105": {"value": "clock", "network_prefix": 369}}'
        fake = f"#!/bin/sh\ncase $* in *json) echo '{account}'; exit;; esac\nread -r known < $0.options\n"
        fake += 'for word; do case $word in --*) case " $known " in *" $word "*) ;; *) exit 4;; esac;; esac; last=$word; done\n[ "$last" = --help ]\n'
        # `taira_deploy_genesis_test.py` compares the first list with what a founding runs.
        commands = [[str(word) for word in command] for command in generator.native_commands(self.bins, "network")]
        known = {name: {word for command in commands if Path(command[0]).name == name for word in command if word.startswith("--")} | {"--help"}
                 for name in ("iroha3d_taira", "iroha", "kagami")}
        known["iroha"].update("--intent --public-inputs --runtime-client-config --validator-client-config --validator-operator-key --onboarding-token "
                              "--inrou-stage-dir --validator-unit --native-edge-capability --known-hosts --pq-seat --output --inventory "
                              "--trusted-public-key --signing-key-fd --authorization --ssh-identity".split())

        def options(name, left_out=""):
            put(self.bins / f"{name}.options", " ".join(sorted(known[name] - {left_out})).encode() + b"\n")
        self.bins.mkdir(parents=True, exist_ok=True)
        with patch.object(subprocess, "run", side_effect=REAL_RUN), patch.object(generator, "CLOCK_KEY", "ed0120" + "7B" * 32):
            for name in known:
                put(self.bins / name, fake.encode(), 0o755)
                options(name)
            reset.check_programs(self.bins)
            for name, words in known.items():
                for word in sorted(words):
                    options(name, word)
                    with self.subTest(word), self.assertRaisesRegex(RuntimeError, f"does not know `{name} .*` with the options of the founding"):
                        reset.check_programs(self.bins)
                options(name)
            options("iroha", "--pq-seat")
            with self.assertRaisesRegex(RuntimeError, "`iroha taira public-reset assemble`"):
                reset.check_programs(self.bins)
            # The last question is for the key of the account that sends the supports.
            options("iroha")
            put(self.bins / "iroha", fake.replace("369", "753").encode(), 0o755)
            with self.assertRaisesRegex(ValueError, "does not belong to this network"):
                reset.check_programs(self.bins)

    def test_apply_provisions_only_a_durable_private_journal_root_before_units(self):
        journal = reset.RUNTIME / "journal-v1"
        provision = reset._provision_units
        with patch.object(native, "sync_directory", wraps=native.sync_directory) as sync:
            def check_journal(*args):
                info = journal.lstat()
                self.assertTrue(stat.S_ISDIR(info.st_mode))
                self.assertEqual(info.st_uid, reset.OWNER)
                self.assertEqual(stat.S_IMODE(info.st_mode), 0o700)
                self.assertFalse(any(journal.iterdir()))
                self.assertFalse((self.output / "apply-started.json").exists())
                sync.assert_any_call(reset.RUNTIME)
                return provision(*args)

            with patch.object(reset, "_provision_units", side_effect=check_journal) as units:
                self.assertTrue(self.deploy()["completed"])
                units.assert_called_once()
                self.profile.assert_called_once_with(b"profile", self.commit)

    def test_existing_journal_preserves_prior_receipts(self):
        journal = reset.RUNTIME / "journal-v1"
        journal.mkdir(mode=0o700)
        receipt = journal / "completed" / ("e" * 64 + ".json")
        put(receipt, b"prior native receipt")
        prior = receipt.stat()
        self.assertTrue(self.deploy()["completed"])
        self.assertTrue(os.path.samestat(prior, receipt.stat()))
        self.assertEqual(receipt.read_bytes(), b"prior native receipt")

    def test_unsafe_journal_mode_is_rejected_without_chmod_or_unit_changes(self):
        journal = reset.RUNTIME / "journal-v1"
        journal.mkdir()
        journal.chmod(0o755)
        with self.assertRaisesRegex(RuntimeError, "unsafe Taira directory"):
            self.deploy()
        self.assertEqual(stat.S_IMODE(journal.stat().st_mode), 0o755)
        self.assertEqual(self.commands, ["assemble"])
        self.assertFalse(any(reset.UNITS.iterdir()))
        self.assertFalse((self.output / "apply-started.json").exists())

    def test_journal_symlink_is_never_followed(self):
        target = reset.RUNTIME / "other"
        target.mkdir(mode=0o700)
        journal = reset.RUNTIME / "journal-v1"
        journal.symlink_to(target, target_is_directory=True)
        with self.assertRaisesRegex(RuntimeError, "direct and absolute"):
            self.deploy()
        self.assertTrue(journal.is_symlink())
        self.assertFalse(any(target.iterdir()))
        self.assertEqual(self.commands, ["assemble"])
        self.assertFalse(any(reset.UNITS.iterdir()))
        self.assertFalse((self.output / "apply-started.json").exists())

    def test_guard_drift_credentials_and_occupied_targets_fail_before_assembly(self):
        slug = reset.ROLES[-1]
        for path, message in ((reset.STATE / slug / "blocks", "has existing state"),
                              (reset.SERVICE / slug / "current", "active selector"),
                              (reset.SERVICE / slug / "releases" / "prior", "prior release")):
            path.parent.mkdir(exist_ok=True)
            path.symlink_to("missing")
            with self.subTest(path=path), self.assertRaisesRegex(RuntimeError, message):
                self.deploy()
            path.unlink()
        (self.custody / "owner-signing-key").chmod(0o644)
        with self.assertRaisesRegex(RuntimeError, "unsafe deployment"):
            self.deploy()
        (self.custody / "owner-signing-key").chmod(0o600)
        put(reset.GUARDS / slug / "guard.json", {})
        with self.assertRaisesRegex(RuntimeError, "guard"):
            self.deploy()
        self.assertFalse(self.commands)

    def test_occupied_native_assembly_fails_before_signing(self):
        self.failure = "occupied"
        with self.assertRaisesRegex(RuntimeError, "validator bindings"):
            self.deploy()
        self.assertEqual(self.commands, ["assemble"])

    def test_failed_preflight_removes_only_new_inactive_units(self):
        self.failure = "preflight"
        with self.assertRaisesRegex(RuntimeError, "preflight failed"):
            self.deploy()
        self.assertFalse(any(reset.UNITS.iterdir()))
        self.assertEqual(self.reloads, 2)
        self.assertNotIn("apply", self.commands)
        self.assertEqual(self.reconciled(), "stopped-before-apply")

    def test_a_signature_that_is_almost_spent_starts_no_apply(self):
        """Native apply would refuse it, but only after the attempt counts as started."""
        source = (Path(reset.__file__).parents[1] / "crates/iroha_cli/src/taira_public_reset.rs").read_text()
        self.assertIn("const MAX_AUTHORIZATION_LIFETIME_MS: u64 = 15 * 60 * 1_000;", source)
        self.assertLess(dual.APPLY_WITHIN, 15 * 60)
        # Whole milliseconds, as in the signature.
        command, now = self.command, int(time.time())
        for late, clock in ((dual.APPLY_WITHIN + 1, "late"), (-1, "set back")):
            def slow(args, directory, *, phase, **kwargs):
                command(args, directory, phase=phase, **kwargs)
                if phase == "preflight":
                    self.clock.time = lambda: now + late
            with self.subTest(clock), patch.object(reset, "time", SimpleNamespace(time=lambda: now)) as self.clock, \
                    patch.object(native, "run_native", side_effect=slow):
                self.commands.clear()
                for name in ("assembly", "native"):
                    shutil.rmtree(self.output / name, ignore_errors=True)
                (self.output / "authorization-started.json").unlink(missing_ok=True)
                with self.assertRaisesRegex(RuntimeError, "too old to start apply. Nothing was applied"):
                    self.deploy()
                self.assertEqual(self.commands, ["assemble", "authorize", "preflight"])
                self.assertFalse(any(reset.UNITS.iterdir()))
                self.assertFalse((self.output / "apply-started.json").exists())
                self.assertEqual(self.reconciled(), "stopped-before-apply")

    def reconciled(self):
        """What --reconcile-commission finds in the real files of this attempt."""
        import taira_kusd_commission as dual
        log = self.output / "deployment.log"
        log.touch(mode=0o600)
        saved = {"operation": self.output.name, "expires_at": 0}
        with self.assertRaises(ValueError):   # The signature is minutes old and still opens native apply.
            dual._negative(reset.RUNTIME, saved, int(time.time()))
        return dual._negative(reset.RUNTIME, saved, int(time.time()) + 1300)

    def test_every_refusal_before_apply_leaves_a_way_on(self):
        def signer(*args):
            raise RuntimeError("signer refused")
        with patch.object(reset.native, "authorize_native", side_effect=signer), self.assertRaisesRegex(RuntimeError, "signer refused"):
            self.deploy()
        self.assertFalse(any(reset.UNITS.iterdir()))
        self.assertNotIn("apply", self.commands)
        self.assertEqual(self.reconciled(), "stopped-before-apply")

    def test_after_a_started_apply_only_the_native_journal_decides(self):
        self.failure = "apply"
        with self.assertRaisesRegex(RuntimeError, "apply failed"):
            self.deploy()
        with self.assertRaisesRegex(ValueError, "native journal evidence exists"):
            self.reconciled()
        shutil.rmtree(reset.RUNTIME / "journal-v1")
        with self.assertRaisesRegex(ValueError, "apply may have started"):
            self.reconciled()

    def test_concurrently_replaced_unit_is_never_removed_on_failure(self):
        self.failure = "replaced"
        with self.assertRaisesRegex(RuntimeError, "could not safely remove"):
            self.deploy()
        self.assertEqual([p.read_bytes() for p in reset.UNITS.iterdir()], [b"foreign"])

    def test_active_unit_blocks_all_new_fragments(self):
        self.busy = "taira-kusd-validator-4.service"
        with self.assertRaisesRegex(RuntimeError, "active"):
            self.deploy()
        self.assertFalse(any(reset.UNITS.iterdir()))
        self.assertEqual(self.reloads, 0)

    def test_apply_without_terminal_receipt_leaves_native_recovery_intact(self):
        self.failure = "missing"
        with self.assertRaisesRegex(RuntimeError, "completed receipt is missing"):
            self.deploy()
        self.assertTrue((self.output / "apply-started.json").exists())
        self.assertEqual(len(list(reset.UNITS.iterdir())), 4)
        self.assertEqual(self.reloads, 1)

    def test_a_missing_vote_carrier_stops_before_the_signature_and_before_the_start(self):
        for name, commands in (("tell_vote_carriers", ["assemble"]), ("check_vote_carriers", ["assemble", "authorize", "preflight"])):
            self.commands.clear()
            for folder in ("assembly", "native"):
                shutil.rmtree(self.output / folder, ignore_errors=True)
            (self.output / "authorization-started.json").unlink(missing_ok=True)
            with self.subTest(name), patch.object(reset, name, side_effect=RuntimeError("not all there")), \
                    self.assertRaisesRegex(RuntimeError, "not all there"):
                self.deploy()
            self.assertEqual(self.commands, commands)
            # Its own units are gone again, and nothing says that the installation has begun.
            self.assertFalse(any(reset.UNITS.iterdir()))
            self.assertFalse((self.output / "apply-started.json").exists())


class VoteCarrierTests(unittest.TestCase):
    """The programs that carry the votes: they must be there, learn the number, and be named when the chain stands still."""
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.folder = Path(temp.name).resolve() / "votes"
        self.folder.mkdir()
        self.folder.chmod(0o755)
        self.enterContext(patch.object(reset, "VOTES", self.folder))
        self.ask = self.enterContext(patch.object(reset.guest, "command", return_value=b"active\n\nactive\n\nactive\n\nactive\n"))

    def test_all_four_must_run(self):
        reset.check_vote_carriers()
        self.ask.assert_called_once_with(["/usr/bin/systemctl", "show", "--property=ActiveState", "--value",
                                          *(f"taira-kusd-votes-keep@{n}.service" for n in range(1, 5))])
        for answer in (b"", b"active\n", b"active\n\nactive\n\nactive\n\ninactive\n", b"active\n\nactive\n\nactive\n\nactivating\n",
                       b"active\n\n" * 5, b"active\n\nactive\n\nactive\n\nfailed\n"):
            self.ask.return_value = answer
            with self.subTest(answer), self.assertRaisesRegex(RuntimeError, "not all there. Install them first"):
                reset.check_vote_carriers()
            with self.subTest(answer), self.assertRaisesRegex(RuntimeError, "not all there"):
                reset.tell_vote_carriers(NETWORK_ID)
        self.assertEqual(list(self.folder.iterdir()), [])

    def test_the_folder_is_that_of_their_own_step(self):
        self.folder.chmod(0o775)
        with self.assertRaisesRegex(RuntimeError, "unsafe folder"):
            reset.tell_vote_carriers(NETWORK_ID)
        self.folder.rmdir()
        with self.assertRaises((OSError, RuntimeError)):
            reset.tell_vote_carriers(NETWORK_ID)
        self.assertFalse(self.folder.exists())

    def test_the_number_is_a_new_file_and_replaces_an_older_one(self):
        number = self.folder / "network"
        number.write_text("TAIRA_NETWORK=" + "0" * 64 + "\n")
        (self.folder / ".network.new").write_text("of an interrupted run")
        before = number.stat().st_ino
        reset.tell_vote_carriers(NETWORK_ID)
        self.assertEqual(number.read_text(), f"TAIRA_NETWORK={NETWORK_ID[5:69].lower()}\n")
        self.assertEqual((len(number.read_bytes()), stat.S_IMODE(number.stat().st_mode)), (79, 0o644))
        self.assertNotEqual(number.stat().st_ino, before)
        self.assertEqual([path.name for path in self.folder.iterdir()], ["network"])
        for wrong in ("checked-network", NETWORK_ID[5:69], ""):
            with self.assertRaises(ValueError):
                reset.tell_vote_carriers(wrong)
        self.assertEqual(number.read_text(), f"TAIRA_NETWORK={NETWORK_ID[5:69].lower()}\n")

    def watch(self, heights):
        """The heights of four validators at each look, ten seconds apart. Returns what the log says."""
        looks, now = iter(heights), [0]

        class Ended:
            def __init__(self):
                self.done, self.over = False, threading.Event()

            def wait(self, seconds):
                now[0] += seconds
                try:
                    self.row = iter(next(looks))
                except StopIteration:
                    self.over.set()
                    return True
                return self.done

            def set(self):
                self.over.wait(5)
        ended = Ended()
        said = io.StringIO()
        with patch.object(reset, "threading", SimpleNamespace(Event=lambda: ended, Thread=threading.Thread)), \
                patch.object(reset, "time", SimpleNamespace(monotonic=lambda: now[0])), \
                patch.object(reset, "_blocks", side_effect=lambda port: next(ended.row)), contextlib.redirect_stderr(said):
            with reset.watch_votes([1, 2, 3, 4]):
                if max((height or 0 for row in heights for height in row), default=0) > 2 or len(heights) > 18:
                    ended.over.set()
                    time.sleep(0.2)
        return said.getvalue()

    def test_a_chain_that_stands_at_its_first_blocks_is_named(self):
        down, one, two, three = [None] * 4, [1] * 4, [2] * 4, [2, 3, 2, 2]
        for height, row in ((1, one), (2, two), (2, [2, None, 1, None])):
            self.assertEqual(self.watch([down] * 30 + [row] * 25),
                             f"[Taira] The chain still stands at block {height}. Without work that is right. If work is waiting, "
                             "the votes do not arrive: look at the carriers (vote_carriers.py --look)\n")
        # It moves, it is not up yet, or the time is not over.
        for heights in ([one] * 5 + [two] * 10 + [three] + [two] * 30, [down] * 60, [down] * 9 + [two] * 15, [two] * 15 + [down] + [two] * 15):
            self.assertEqual(self.watch(heights), "")

    def test_a_failure_of_the_installer_comes_through(self):
        with self.assertRaisesRegex(RuntimeError, "apply failed"), patch.object(reset, "_blocks", return_value=None):
            with reset.watch_votes([1]):
                raise RuntimeError("apply failed")


if __name__ == "__main__":
    unittest.main()
