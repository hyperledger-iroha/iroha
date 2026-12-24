"""Fresh genesis orchestration with isolated local units and simulated native CLI reports."""
from __future__ import annotations

import copy
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import taira_deploy_genesis as generator
import taira_deploy_reset as reset
import taira_retry as native
from taira_constants import GENESIS_HASH, NETWORK_ID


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
        }
        put(self.output / "public-inputs/public-inputs.json",
            dict(network_id="checked-network", genesis_hash="new-genesis", canary_public_key="key",
                 canary_onboarding_request={"permissions": []}), 0o644)
        put(Path(self.genesis["validator_clients_file"]),
            [dict(slug=slug, probe_origin=f"http://127.0.0.1:{8080+i}/")
             for i, slug in enumerate(reset.ROLES)])
        put(Path(self.genesis["faucet_policy"]), {"amount": "25"})
        for name in ("known_hosts", "owner-signing-key", "id_ed25519"):
            put(self.custody / name, b"private-test-placeholder")
        trusted = put(self.custody / "trusted-public-key.json", {"public_key": "operator"})
        guest = dict(endpoint={"user": "root"}, custody_root=str(reset.GUARDS),
                     dispatcher_path="/usr/local/libexec/iroha-taira-public-reset-v1",
                     dispatcher_sha256="c" * 64, platform={"kvm_api_version": 12})
        edge = dict(endpoint={"user": "edge"}, custody_root="/home/edge/custody",
                    owner_home="/home/edge", guard_sha256="d" * 64, platform={"kvm_api_version": 0})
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
            unit = self.output / "units-initial" / f"iroha3d-{slug}.service"
            put(unit, f"public unit {slug}".encode(), 0o644)
            self.genesis["initial_units"].append(str(unit))
        put(self.custody / "native-edge-capability.json", dict(
            schema="iroha.taira.public-reset.native-edge-capability.v1",
            captured_hosts=dict(provider="ovh", validator_guest=guest, native_edge=edge),
            incumbent=dict(claims=dict(next_genesis_hash="prior-genesis", release={"commit": "old"},
                owned_publication=dict(publication=dict(file={"path": "/edge/include.conf"}))))))
        self.route()
        self.commands = []
        self.failure = None
        self.reloads = 0
        self.busy = None
        self.deployment = None
        self.enterContext(patch.object(generator, "prepare_beacon", side_effect=self.beacon))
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

    def beacon(self, output, bins, intent):
        self.assertEqual((output, bins), (self.output, self.bins))
        self.intent = json.loads(intent.read_text())
        return dict(beacon_inputs=str(output / "beacon-inputs.json"),
                    beacon_units=[str(output / f"beacon-{i}") for i in range(4)])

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
        put(assembly / "authorization.json", {"owner": "signed"})

    def command(self, args, directory, *, phase, **kwargs):
        self.commands.append(phase)
        self.assertEqual(args[:4], [self.bins / "iroha", "taira", "public-reset", phase])
        self.assertNotIn(str(self.custody / "owner-signing-key"), list(map(str, args)))
        if phase == "assemble":
            self.local = args[6:-2]
            self.assembled = copy.deepcopy(self.intent)
            self.assembled.update(next_genesis_hash="new-genesis", operator_public_key="ed0120" + "A"*64,
                                  inrou_stage_tree_sha256="1"*64, inrou_canary={"stage_tree_sha256": "1"*64})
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
            self.assertNotIn("--beacon-inputs", args)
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
                                  self.manifest, self.custody, apply=apply, deployment=self.deployment)

    def route(self, live=None, *, custody=None, captured=None):
        """Publish the live include, its captured digest and the custody copy."""
        if live is None:
            live = b"".join(b"upstream taira_peer_%d_upstream {\n  server 127.0.0.1:%d;\n  keepalive 16;\n}\n"
                            b"server {\n  listen unix:/run/peer%d.sock;\n  server_name taira.sora.org;\n}\n"
                            % (i, port, i) for i, port in enumerate(reset.guest.ORIGINAL_PORTS))
        path = reset.RUNTIME / "edge/taira.conf"
        digest = put(path, live, 0o644)
        put(self.custody / "taira.conf", live if custody is None else custody, 0o640)
        cap = self.custody / "native-edge-capability.json"
        capability = json.loads(cap.read_text())
        capability["incumbent"]["claims"].update(owner_uid=os.geteuid(), owned_publication=dict(
            publication=dict(file={"path": str(path)}, sha256=captured or digest)))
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
            unit = reset.UNITS / f"iroha3d-{slug}.service"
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
        report = self.deploy(apply=False)
        self.assertFalse(report["completed"])
        self.assertEqual(self.commands, ["assemble"])
        self.assertEqual(report["previous_network_id"], NETWORK_ID)
        self.assertEqual(self.intent["previous_genesis_hash"], GENESIS_HASH)
        self.assertEqual(self.reloads, 0)
        self.assertEqual(self.probe.call_count, 4)
        self.assertNotIn("private-test-placeholder", json.dumps(self.intent))
        for i, row in enumerate(self.intent["validators"]):
            self.assertEqual(row["initial_state"]["state"], "admitted_release")
            prior = row["initial_state"]["value"]
            ledger = (reset.STATE / row["slug"]).stat()
            self.assertEqual(prior["service_state"],
                             {"state": "running", "value": {"device": ledger.st_dev, "inode": ledger.st_ino}})
            self.assertEqual([a["role"] for a in prior["artifacts"]],
                             ["iroha3d", "config", "genesis", "genesis_hash", "validator_unit"])
            self.assertEqual([a["mode"] for a in prior["artifacts"]], [0o755, 0o600, 0o644, 0o644, 0o644])
            self.assertEqual(len(prior["argv"]), 5 if not i else 4)
            self.assertEqual(prior["argv"][0], str(reset.SERVICE / row["slug"] / "current/bin/iroha3d_taira"))
            self.assertTrue(prior["artifacts"][1]["path"].endswith("/config/beacon.toml"))

    def test_updated_daemon_keeps_distinct_configuration_and_unit_provenance(self):
        self.occupied(updated=True)
        self.assertFalse(self.deploy(apply=False)["completed"])
        self.assertEqual(self.commands, ["assemble"])
        self.assertEqual(self.reloads, 0)
        self.assertEqual(self.installed_units, {p: p.read_bytes() for p in reset.UNITS.iterdir()})
        for row in self.intent["validators"]:
            prior = row["initial_state"]["value"]
            self.assertEqual(prior["commit"], "1" * 40)
            self.assertEqual(prior["argv"][0], self.deployment["current"]["daemon"])
            self.assertEqual([a["source_commit"] for a in prior["artifacts"]],
                             ["2" * 40, "1" * 40, "1" * 40, "1" * 40, "2" * 40])
            ledger = Path(row["state_root"]) / self.deployment["kura_hash_journal"]
            self.assertEqual(ledger.read_bytes(), b"old ledger")

    def test_occupied_refuses_mismatched_network_or_incomplete_routine_update(self):
        self.occupied(updated=True)
        cap = self.custody / "native-edge-capability.json"
        raw = cap.read_bytes()
        put(cap, raw.replace(GENESIS_HASH.encode(), b"1" * 64))
        with self.assertRaisesRegex(RuntimeError, "captured Taira"):
            self.deploy(apply=False)
        put(cap, raw)
        put(self.receipt, dict(json.loads(self.receipt.read_text()), state_preserved=False))
        with self.assertRaisesRegex(RuntimeError, "completed update"):
            self.deploy(apply=False)
        self.assertFalse(self.commands)

    def test_existing_v1_completed_update_uses_its_canonical_paths(self):
        self.occupied(updated=True, version="v1")
        self.assertFalse(self.deploy(apply=False)["completed"])
        for row in self.intent["validators"]:
            prior = row["initial_state"]["value"]
            self.assertTrue(prior["artifacts"][1]["path"].endswith("/config/config.toml"))
            self.assertTrue(prior["argv"][2].endswith("/current/config/config.toml"))
        self.assertNotIn("config_filename", self.deployment)

    def test_occupied_never_downgrades_a_stopped_or_changed_seat_to_vacant(self):
        self.occupied()
        state = next(iter(self.processes.values()))
        state["ActiveState"] = "failed"
        with self.assertRaisesRegex(RuntimeError, "running predecessor"):
            self.deploy(apply=False)
        state["ActiveState"] = "active"
        put(reset.PROC / "1000/cmdline", b"unrelated\0")
        with self.assertRaisesRegex(RuntimeError, "running command"):
            self.deploy(apply=False)
        self.assertFalse(self.commands)

    def test_occupied_signs_only_the_state_directory_that_stays_in_place(self):
        self.occupied()
        state = reset.STATE / reset.ROLES[0]
        replica = state.with_name("replica")

        def swap(index, **_kwargs):
            if index == 0:
                state.rename(state.with_name("original"))
                replica.rename(state)

        shutil.copytree(state, replica)
        self.probe.side_effect = swap
        with self.assertRaisesRegex(RuntimeError, "changed during observation"):
            self.deploy(apply=False)
        self.assertFalse(self.commands)

    def test_occupied_requires_exact_prior_genesis_and_an_unused_candidate_release(self):
        self.occupied()
        service = reset.SERVICE / reset.ROLES[-1]
        target = service / "releases" / self.commit
        target.mkdir()
        with self.assertRaisesRegex(RuntimeError, "distinct unoccupied"):
            self.deploy(apply=False)
        target.rmdir()
        genesis = service / "releases" / self.deployment["config_release"] / "genesis"
        put(genesis / "genesis.json", b"different wire", 0o644)
        with self.assertRaisesRegex(RuntimeError, "genesis bytes differ"):
            self.deploy(apply=False)
        put(genesis / "genesis.sha256", b"1" * 64 + b"\n", 0o644)
        with self.assertRaisesRegex(RuntimeError, "installed release differs"):
            self.deploy(apply=False)
        self.assertFalse(self.commands)

    def test_updated_receipt_and_role_digests_are_pinned_before_preview(self):
        self.occupied(updated=True)
        unit = next(iter(self.installed_units))
        put(unit, self.installed_units[unit] + b"\n", 0o644)
        with self.assertRaisesRegex(RuntimeError, "installed release differs"):
            self.deploy(apply=False)
        put(unit, self.installed_units[unit], 0o644)
        plan = self.receipt.parent / "intent.json"
        put(plan, plan.read_bytes() + b"\n")
        with self.assertRaisesRegex(RuntimeError, "digest differs"):
            self.deploy(apply=False)
        self.assertFalse(self.commands)

    def test_occupied_cannot_be_previewed_as_vacant(self):
        self.occupied()
        self.failure = "vacant"
        with self.assertRaisesRegex(RuntimeError, "validator bindings"):
            self.deploy(apply=False)
        self.assertEqual(self.commands, ["assemble"])

    def test_occupied_apply_stops_before_assembly_or_authorization(self):
        self.occupied()
        with self.assertRaisesRegex(RuntimeError, "certified full-State transition"):
            self.deploy()
        self.assertFalse(self.commands)
        self.assertFalse((self.output / "assembly").exists())
        self.assertEqual(self.reloads, 0)
        self.assertEqual(self.installed_units, {p: p.read_bytes() for p in reset.UNITS.iterdir()})
        for slug in reset.ROLES:
            ledger = reset.STATE / slug / self.deployment["kura_hash_journal"]
            self.assertEqual(ledger.read_bytes(), b"old ledger")

    def test_owner_exception_hands_the_live_predecessor_to_the_native_coordinator(self):
        self.occupied(updated=True)
        self.enterContext(patch.object(reset.guest, "REPLACEABLE_TAIRA", NETWORK_ID))
        report = self.deploy()
        self.assertTrue(report["completed"])
        self.assertEqual(report["previous_network_id"], NETWORK_ID)
        self.assertEqual(self.commands, ["assemble", "authorize", "preflight", "apply"])
        self.assertEqual({row["initial_state"]["state"] for row in self.intent["validators"]}, {"admitted_release"})
        # Python never touches the predecessor's units, state or services.
        self.assertEqual(self.reloads, 0)
        self.assertEqual(self.installed_units, {p: p.read_bytes() for p in reset.UNITS.iterdir()})
        self.assertEqual(self.probe.call_count, 8)
        # The controller checks the labels after it pins the new network.
        self.label.assert_not_called()

    def test_no_deployment_can_take_the_main_public_name(self):
        self.occupied()
        self.enterContext(patch.object(reset.guest, "REPLACEABLE_TAIRA", NETWORK_ID))
        live = self.route()
        new = live
        for port, own in zip(reset.guest.ORIGINAL_PORTS, self.deployment["ports"], strict=True):
            new = new.replace(b":%d;" % port, b":%d;" % own)
        serve, same = "must serve the original network", "must republish the live public route unchanged"
        occupied = self.deployment
        for name, arguments, message in (
            ("live route still serves the reset network", dict(live=new), serve),
            ("one seat serves the reset network", dict(live=live.replace(b":18883;", b":8083;")), serve),
            ("one original seat is missing", dict(live=live.replace(b"  server 127.0.0.1:18883;\n", b"")), serve),
            ("an extra upstream", dict(live=live + b"upstream other {\n  server 127.0.0.1:9000;\n}\n"), serve),
            ("a direct pass to a reset seat", dict(live=live + b"location / { proxy_pass http://[::1]:8081; }\n"), serve),
            ("custody would move the name", dict(live=live, custody=new), same),
            ("custody differs in one byte", dict(live=live, custody=live + b"\n"), same),
            ("the capture is stale", dict(live=live, captured="0" * 64), "digest differs"),
        ):
            for seats, self.deployment in (("occupied", occupied), ("vacant", None)):
                with self.subTest(name, seats=seats), self.assertRaisesRegex(RuntimeError, message):
                    self.route(**arguments)
                    self.deploy()
        self.deployment = occupied
        self.assertEqual(self.commands, [])
        self.assertFalse((self.output / "assembly").exists())
        self.assertEqual(self.installed_units, {p: p.read_bytes() for p in reset.UNITS.iterdir()})
        self.route(live)
        self.assertTrue(self.deploy()["completed"])

    def test_owner_exception_stops_on_drift_or_preflight_without_touching_units(self):
        self.occupied()
        self.enterContext(patch.object(reset.guest, "REPLACEABLE_TAIRA", NETWORK_ID))
        self.failure = "drift"
        with self.assertRaisesRegex(RuntimeError, "predecessor or custody changed"):
            self.deploy()
        self.assertEqual(self.commands, ["assemble", "authorize"])
        self.assertEqual(self.reloads, 0)
        self.assertEqual(self.installed_units, {p: p.read_bytes() for p in reset.UNITS.iterdir()})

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
        self.assertIn("--beacon-validator-unit", self.local)
        self.assertIn("--inrou-stage-dir", self.local)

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
        for path in (reset.STATE / slug / "blocks", reset.SERVICE / slug / "current",
                     reset.SERVICE / slug / "releases" / "prior"):
            path.parent.mkdir(exist_ok=True)
            path.symlink_to("missing")
            with self.subTest(path=path), self.assertRaises(RuntimeError):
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

    def test_concurrently_replaced_unit_is_never_removed_on_failure(self):
        self.failure = "replaced"
        with self.assertRaisesRegex(RuntimeError, "could not safely remove"):
            self.deploy()
        self.assertEqual([p.read_bytes() for p in reset.UNITS.iterdir()], [b"foreign"])

    def test_active_unit_blocks_all_new_fragments(self):
        self.busy = "iroha3d-taira-validator-4.service"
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


if __name__ == "__main__":
    unittest.main()
