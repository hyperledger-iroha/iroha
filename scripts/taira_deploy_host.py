"""OVH host operations for deploy_taira. Only public units and receipts enter Python.

The controller sends this module and the existing guest verifier over the pinned
SSH route. Fresh installation runs from the authenticated release import.
"""
from __future__ import annotations

import ast
import contextlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys

import taira_update_guest as guest

RUNTIME = Path("/private/runtime/taira-public-reset")
CONFIG = Path("/srv/taira")
STATE = Path("/var/lib/taira")
UNITS = Path("/etc/systemd/system")
ROLES = tuple(f"taira-validator-{index}" for index in range(1, 5))
CATALOG_UNITS = tuple(f"taira-public-catalog8-validator-{index}.service" for index in range(1, 5))
JOURNALS = ("storage/blocks/canonical/blocks.hashes", "storage/kura/blocks/canonical/blocks.hashes")
ORIGIN = "https://taira.sora.org"


def private_dir(path):
    """Reject implicit provisioning, unsafe ancestors and symlinked roots."""
    guest.need(stat.S_IMODE(guest.stamp(path, True)[2]) == 0o700,
               f"expected pre-provisioned private directory at {path}")


def unit_path(role):
    return UNITS / f"iroha3d-{role}.service"


def vacant():
    """Only independently provisioned, empty seats can enter fresh genesis."""
    for name in CATALOG_UNITS:
        guest.need(not os.path.lexists(UNITS / name), f"{name} occupies Taira")
        loaded = guest.command(["/usr/bin/systemctl", "show", "--property=LoadState",
                                "--value", name], timeout=15, allowed_exit_codes=(0, 4))
        guest.need(loaded.strip() == b"not-found", f"{name} already has a systemd definition")
    private_dir(RUNTIME / "authority")
    for role in ROLES:
        state = STATE / role
        service = CONFIG / role
        private_dir(state)
        guest.stamp(service, True)
        guard = STATE / ".public-reset-control-v1" / role / "guard.json"
        guest.stamp(guard)
        guest.need(not any(state.iterdir()) and not os.path.lexists(unit_path(role)),
                   f"{role} has retained state or a unit. Refusing to initialize")
        for child in service.iterdir():
            guest.stamp(child, True)
            guest.need(child.name in {"releases", ".public-reset-upload-v1"} and not any(child.iterdir()),
                       f"{role} has an existing service or upload. Refusing to initialize")
    # Reject a partially registered service even if its fragment is missing.
    for role in ROLES:
        result = guest.command(["/usr/bin/systemctl", "show", "--property=LoadState",
                                "--value", unit_path(role).name], timeout=15, allowed_exit_codes=(0, 4))
        guest.need(result.strip() == b"not-found", f"{role} already has a systemd definition")


def unit_manifest(raw, index):
    """Extract the public generator location from the native launcher's literal binding."""
    line, = (s for s in raw.decode().splitlines() if s.startswith("ExecStart="))
    code = json.loads(line.removeprefix("ExecStart=/usr/bin/python3 -c ")).replace("%%", "%").replace("$$", "$")
    key, = (ast.literal_eval(node.value) for node in ast.parse(code).body
            if isinstance(node, ast.Assign) and len(node.targets) == 1
            and isinstance(node.targets[0], ast.Name) and node.targets[0].id == "runtime_key")
    network = Path(key).parents[2]
    guest.need(network.parent.parent == RUNTIME and network.name == "network"
               and Path(key) == network / "runtime" / "taira-runtime-signers" / f"peer{index}.private_key",
               "validator does not use the generated Taira runtime signer layout")
    path = network / "genesis.json"
    guest.stamp(path)
    return str(path)


def installation(network_id, ports, renderer_sha256):
    """Recover a native genesis installation or a completed maintained update."""
    selectors = [os.path.lexists(CONFIG / role / "current") for role in ROLES]
    if not any(selectors):
        vacant()
        return {"action": "initialize"}
    guest.need(all(selectors), "mixed validator selectors. Reconcile the current deployment first")
    rows, daemons = [], {}
    for index, role in enumerate(ROLES):
        current = CONFIG / role / "current"
        target = Path(os.readlink(current))
        guest.need(target.parent == CONFIG / role / "releases" and re.fullmatch("[0-9a-f]{40}", target.name),
                   "unrecognized release selector")
        guest.stamp(target, True)
        unit = unit_path(role)
        before = guest.stamp(unit)
        guest.need(before[6] <= 128 * 1024, "unit is too large")
        raw = unit.read_bytes()
        guest.need(before == guest.stamp(unit), "unit changed during selection")
        cmd = guest.unit_command(raw)
        guest.need(len(cmd) == 4 and cmd[1] == "--config" and cmd[3] == "--sora"
                   and Path(cmd[2]).parent == current / "config"
                   and Path(cmd[2]).name in ("beacon.toml", "config.toml"), "unknown Taira service command")
        journals = [name for name in JOURNALS if os.path.lexists(STATE / role / name)]
        guest.need(len(journals) == 1, f"{role} lacks a unique retained Kura journal")
        guest.stamp(STATE / role / journals[0])
        if cmd[0] == str(current / "bin/iroha3d_taira"):
            daemon = target / "bin/iroha3d_taira"
            daemons[role] = dict(command=cmd[0], resolved=str(daemon), size=guest.stamp(daemon)[6],
                                 sha256=guest.native_digest(daemon))
            op = None
            manifest = unit_manifest(raw, index)
        else:
            match = re.fullmatch(re.escape(str(RUNTIME)) + r"/release-([0-9a-f]{40})-(update-[0-9a-f]{32})/bin/iroha3d_taira", cmd[0])
            guest.need(match, "unknown daemon release. No fresh installation attempted")
            op, manifest = match.groups(), None
        rows.append((target.name, Path(cmd[2]).name, journals[0], op, manifest))
    guest.need(len(set(rows)) == 1, "the four validator installations disagree")
    config_release, config_filename, journal, op, manifest = rows[0]
    base = dict(provider="ovh", runtime_root=str(RUNTIME), config_root=str(CONFIG), state_root=str(STATE),
                roles=list(ROLES), config_release=config_release, network_id=network_id, public_origin=ORIGIN)
    if op is not None:
        commit, attempt = op
        retained = RUNTIME / attempt
        private_dir(retained)
        plan = guest.retained_public_record(retained, "intent.json")
        done = guest.retained_public_record(retained, "result.json")
        guest.need(plan["commit"] == done["commit"] == commit and plan["operation"] == attempt
                   and plan["network_id"] == done["network_id"] == network_id
                   and done["runtime_update_complete"] is True and done["state_preserved"] is True
                   and all(plan["deployment"].get(k) == v for k, v in base.items())
                   and plan["deployment"].get("config_filename", "config.toml") == config_filename
                   and plan["deployment"].get("kura_hash_journal", JOURNALS[1]) == journal,
                   "installed release has no matching completed update. Reconcile the attempt first")
        return {"action": "resume", "plan": plan}
    guest.ROLES, guest.PORTS, guest.NETWORK = ROLES, tuple(ports), network_id
    heights = [guest.public_identity(i, expected_commit=config_release)["height"] for i in range(4)]
    base.update(schema="taira.runtime-deployment.v2", config_filename=config_filename,
                kura_hash_journal=journal, genesis_manifest=manifest, ports=ports,
                replay_floor=min(heights), renderer_sha256=renderer_sha256,
                current=dict(kind="observed-installation", commit=config_release, daemons=daemons))
    return {"action": "adopt", "deployment": base}


def verify_running(network_id, ports, renderer_sha256, commit, digests):
    """Prove a repeat deployment is already current, including its companion programs."""
    request = {"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}
    with guest.deployment_locks(request):
        observed = installation(network_id, ports, renderer_sha256)
        if observed["action"] == "resume":
            plan = observed["plan"]
            deployment = plan["deployment"]
            guest.need(plan["commit"] == commit, "release changed during deployment")
            directory = RUNTIME / f"release-{commit}-{plan['operation']}" / "bin"
            directories = [directory]
            executables = [directory / "iroha3d_taira"] * 4
        else:
            guest.need(observed["action"] == "adopt", "validators disappeared during deployment")
            deployment = observed["deployment"]
            guest.need(deployment["current"]["commit"] == commit, "release changed during deployment")
            directories = [CONFIG / role / "releases" / commit / "bin" for role in ROLES]
            executables = [directory / "iroha3d_taira" for directory in directories]
        guest.need(set(digests) == {name for name, _ in guest.UPDATE_BINARIES}, "incomplete release")
        for directory in directories:
            for name, digest in digests.items():
                guest.need(guest.native_digest(directory / name) == digest,
                           f"installed {name} differs from this release")
        guest.ROLES, guest.PORTS, guest.NETWORK = ROLES, deployment["ports"], network_id
        for i, role in enumerate(ROLES):
            unit = unit_path(role).name
            state = guest.systemd(unit)
            guest.need(state["ActiveState"] == "active" and state["SubState"] == "running"
                       and os.readlink(f"/proc/{int(state['MainPID'])}/exe") == str(executables[i]),
                       f"{role} is not running the selected executable")
            guest.public_identity(i, expected_commit=commit, minimum_height=deployment["replay_floor"])
            guest.public_probe(i, "/readyz")
            guest.need(state == guest.systemd(unit), f"{role} changed during verification")
        return {"commit": commit, "network_id": network_id, "verified": True}


def inspect_host(network_id, ports, renderer_sha256, commit):
    """Hold deployment locks for the entire selection, including vacancy checks."""
    # The BPNG installation predates the native lock directories. This early
    # observation can only report occupancy. Recheck vacancy under the locks.
    if any(os.path.lexists(UNITS / name) for name in CATALOG_UNITS):
        return {"action": "catalog8-occupied"}
    request = {"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}
    with guest.deployment_locks(request):
        observed = installation(network_id, ports, renderer_sha256)
        if observed["action"] == "adopt" and observed["deployment"]["config_release"] != commit:
            # A current snapshot can trail the serving tip on an idle chain.
            # The updater independently authenticates every selected checkpoint,
            # checks the serving heights and replays through the actual Kura tips.
            deployment = observed["deployment"]
            for role in ROLES:
                invocation = guest.systemd(unit_path(role).name)["InvocationID"]
                proof = guest.checkpoint_native_proof(guest.snapshot_events(role, invocation))
                guest.need(proof and proof[0] > 0, f"{role} has no native positive-height checkpoint")
                deployment["replay_floor"] = min(deployment["replay_floor"], proof[0])
        return observed


def validate_replacement(plan, decision, commit, result_sha, digests):
    """Bind the four replay checks to this exact signed build and Taira installation."""
    guest.validate_update_plan_shape(plan)
    guest.validate_incompatible_decision(decision, plan)
    deployment = plan["deployment"]
    guest.need(deployment["provider"] == "ovh" and deployment["public_origin"] == ORIGIN
               and deployment["roles"] == list(ROLES) and deployment["runtime_root"] == str(RUNTIME)
               and deployment["config_root"] == str(CONFIG) and deployment["state_root"] == str(STATE)
               and plan["network_id"] == deployment["network_id"] and "failed_start" not in plan
               and commit == plan["commit"] != deployment["current"]["commit"]
               and plan["build_result_sha256"] == result_sha
               and {name: digest for name, _, digest, _ in guest.artifact_identity(plan["artifacts"])} == digests,
               "replay evidence differs from the selected Taira release or installation")


def incompatible_installation(commit, result_sha, digests, decision):
    """Reopen the original pre-stop evidence on the host, never a controller-supplied inventory."""
    operation = decision["operation"]
    guest.need(re.fullmatch("update-[0-9a-f]{32}", operation), "invalid replay operation")
    directory = RUNTIME / operation
    request = {"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}
    with guest.deployment_locks(request):
        private_dir(directory)
        plan = guest.retained_public_record(directory, "intent.json")
        validate_replacement(plan, decision, commit, result_sha, digests)
        guest.need(guest.retained_public_record(directory, "incompatible.json") == decision
                   and not any(os.path.lexists(directory / marker) for marker in
                               ("stop-intent.json", "stopped.json", "result.json", "failure.json",
                                "rollback.json", "reconciliation-required.json")),
                   "missing or conflicting pre-stop replay evidence")
        guest.configure(plan)
        before = guest.retained_public_record(directory, "retained-entry.json")
        guest.need(tuple(row["role"] for row in before) == ROLES, "incomplete replay cohort")
        for row, unit in zip(before, plan["units"], strict=True):
            current = guest.retained_identity(unit)
            guest.compare_retained_identity(row, current)
            guest.need(current["role"] == row["role"] and current["unit_stamp"] == row["unit_stamp"],
                       "installed validator changed since replay")
        guest.verify_stopped_cohort_prefixes(decision["tips"])
    return plan["deployment"]


def initialize(commit, result_sha, operation, digests, decision=None):
    """Prepare and authorize a new network using only verified host-local assets."""
    guest.need(re.fullmatch("[0-9a-f]{40}", commit) and re.fullmatch("[0-9a-f]{64}", result_sha)
               and re.fullmatch("cutover-[0-9a-f]{32}", operation), "invalid fresh deployment identity")
    imported = RUNTIME / f"release-import-{commit}-{result_sha}"
    source = imported / "source/source"
    bins = imported / "artifacts/bin"
    output = RUNTIME / operation
    custody = RUNTIME / "authority"
    guest.require_ovh_host({"provider": "ovh"})
    private_dir(RUNTIME)
    guest.stamp(imported / "completed.json")
    guest.need(set(digests) == {name for name, _ in guest.UPDATE_BINARIES}, "incomplete signed release")
    for name, digest in digests.items():
        guest.need(guest.native_digest(bins / name) == digest, f"imported {name} changed after transfer")
    # The release controller already verified the imported Git graph. Recheck
    # its commit and the worktree before importing its Python orchestration.
    git = ["/usr/bin/git", "--no-replace-objects", "-C", source]
    guest.need(guest.command([*git, "rev-parse", "HEAD"]).strip() == commit.encode()
               and not guest.command([*git, "status", "--porcelain", "--untracked-files=all"]),
               "imported signed source changed after transfer")
    os.chdir(source)
    sys.path.insert(0, str(source / "scripts"))
    from taira_deploy_genesis import prepare_genesis
    from taira_deploy_reset import check_occupied, check_vacant, deploy_reset

    if decision is None:
        vacant()
        check_vacant(custody)
    else:
        from taira_deploy_history import capture, verify_archive
        deployment = incompatible_installation(commit, result_sha, digests, decision)
        check_occupied(custody, deployment)
    output.mkdir(mode=0o700)
    manifest = output / "source-manifest.json"
    with manifest.open("xb") as out, (output / "source-manifest.stderr").open("xb") as err:
        subprocess.run([bins / "iroha", "taira", "public-reset", "source-manifest", "--source-root", source],
                       cwd=source, stdin=subprocess.DEVNULL, stdout=out, stderr=err, check=True)
    with (output / "deployment.log").open("x") as log, contextlib.redirect_stdout(log):
        genesis = prepare_genesis(output, bins, commit, Path("/private/runtime/taira-inrou-canary"), manifest)
        if decision is None:
            report = deploy_reset(output, bins, commit, genesis, manifest, custody, apply=True)
        else:
            guest.need(genesis["network_id"] != deployment["network_id"], "genesis identity did not change")
            original = capture(output, deployment, decision)
            report = deploy_reset(output, bins, commit, genesis, manifest, custody, apply=True, deployment=deployment)
    guest.need(report["completed"] is True and report["commit"] == commit
               and report["network_id"] == genesis["network_id"] and report["qualification_scope"] == "full_inrou",
               "native coordinator did not prove full Taira deployment")
    result = {key: report[key] for key in ("completed", "commit", "network_id", "qualification_scope")}
    if decision is not None:
        guest.need(report["previous_network_id"] == deployment["network_id"], "wrong predecessor")
        result.update(previous_network_id=report["previous_network_id"],
                      bpng_archive=verify_archive(output, original, report["network_id"]))
    return result
