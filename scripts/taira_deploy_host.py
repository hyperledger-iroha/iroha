"""OVH host operations for deploy_taira. Only public units and receipts enter Python.

The controller sends this module and the existing guest verifier over the pinned
SSH route. Fresh installation runs from the authenticated release import.
"""
from __future__ import annotations

import ast
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import socket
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
# OVH routes these public listeners to peer0 through peer3 in this order.
# Other applications already occupy ports 8081 through 8083 on this host.
OVH_BASE_PORT = 28880
OVH_PUBLIC_ORIGINS = tuple(f"{ORIGIN}:{port}/" for port in (9442, 9444, 9443, 9441))


def api_ports(base_port):
    """Validate the four consecutive loopback listeners on both controller and host."""
    guest.need(type(base_port) is int and 1 <= base_port <= 65532,
               "four consecutive Torii ports require a base port in 1..65532")
    return list(range(base_port, base_port + len(ROLES)))


def check_free_ports(ports, p2p_base=None):
    """Check Torii and peer listeners together before activating the new validators."""
    with contextlib.ExitStack() as stack:
        bindings = [("Torii", port) for port in ports]
        if p2p_base is not None:
            bindings.extend(("P2P", p2p_base + i) for i in range(len(ROLES)))
        for label, port in bindings:
            listener = stack.enter_context(socket.socket(socket.AF_INET, socket.SOCK_STREAM))
            try:
                listener.bind(("127.0.0.1", port))
            except OSError as error:
                raise RuntimeError(f"{label} cannot bind 127.0.0.1:{port}") from error


def private_dir(path):
    """Reject implicit provisioning, unsafe ancestors and symlinked roots."""
    guest.need(stat.S_IMODE(guest.stamp(path, True)[2]) == 0o700,
               f"expected pre-provisioned private directory at {path}")


def unit_path(role):
    return UNITS / f"iroha3d-{role}.service"


def require_catalog8_absent():
    """Reject both installed and still loaded Catalog8 units before any reset."""
    for name in CATALOG_UNITS:
        guest.need(not os.path.lexists(UNITS / name), f"{name} occupies Taira")
        loaded = guest.command(["/usr/bin/systemctl", "show", "--property=LoadState",
                                "--value", name], timeout=15, allowed_exit_codes=(0, 4))
        guest.need(loaded.strip() == b"not-found", f"{name} already has a systemd definition")


def vacant():
    """Only independently provisioned, empty seats can enter fresh genesis."""
    require_catalog8_absent()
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


def completed_cutover(manifest, release, ports):
    """Bind the exact native completion and proof to the selected genesis and ports."""
    import taira_constants as constants
    import taira_retry as native

    attempt = Path(manifest).parents[1]
    guest.need(attempt.parent == RUNTIME and re.fullmatch("cutover-[0-9a-f]{32}", attempt.name)
               and Path(manifest) == attempt / "network/genesis.json", "unknown Taira commissioning path")
    root = RUNTIME / "journal-v1"
    for directory in (RUNTIME, attempt, root):
        private_dir(directory)
    guest.need(not any(root.glob("*.journal.json")), "pending native Taira deployment")
    proof = native.completed_attempt({"runtime_root": str(RUNTIME)}, attempt, required=True)
    inventory = proof["inventory"]
    native.require_candidate_probe_inventory(inventory)
    nonce = inventory["authorization_nonce"]
    guest.need(inventory["schema"] == "iroha.taira.public-reset.executor-inventory.v1"
               and inventory["qualification_scope"] == "full_inrou"
               and inventory["chain_id"] == constants.CHAIN_ID
               and inventory["chain_discriminant"] == constants.CHAIN_DISCRIMINANT
               and inventory["revision"]["commit"] == release
               and re.fullmatch("[0-9a-f]{32}", nonce)
               and inventory["deployment_id"] == f"taira-public-{release[:8]}-{nonce}"
               and [c["probe_origin"] for c in inventory["validator_clients"]]
               == [f"http://127.0.0.1:{port}/" for port in ports],
               "Taira commissioning inventory differs from the selected installation")
    # Retired deployments can coexist. The same deployment cannot have two
    # completion receipts, even under different authorization hashes.
    for index, path in enumerate((root / "completed").glob("*.json")):
        guest.need(index < 4096, "too many Taira completion receipts")
        if path != Path(proof["path"]):
            other = native.decode(native.public_record(path, owner=0, private=True, limit=1024**2))
            guest.need(other["deployment_id"] != inventory["deployment_id"]
                       and other["authorization_nonce"] != nonce, "ambiguous Taira commissioning")
    genesis = inventory["next_genesis_hash"]
    network = constants.network_id_from_genesis_hash(genesis)
    retained = inventory["beacon_bootstrap"]["genesis_manifest"]
    guest.need(native.public_record(attempt / "network/genesis.expected_hash", owner=0, limit=75)
               == (network + "\n").encode()
               and isinstance(retained, list) and native.public_record(manifest, owner=0) == bytes(retained),
               "commissioned Taira genesis manifest or NetworkId changed")
    return dict(network_id=network, commit=release, receipt_sha256=proof["sha256"]), inventory


def commissioning(manifest, release, ports, journal, units, plan):
    """Recover a lost pin under both deployment locks after checking every live seat.

    A routine update changes only the launcher daemon path, leaving the
    original network and release selected.
    """
    import taira_retry as native

    proof, inventory = completed_cutover(manifest, release, ports)
    network = proof["network_id"]
    genesis = inventory["next_genesis_hash"]
    final_units = inventory["beacon_bootstrap"]["final_units"]
    active_commit = release
    daemon = None
    if plan is not None:
        guest.validate_update_plan_shape(plan)
        guest.need(plan["network_id"] == network and plan["deployment"]["genesis_manifest"] == manifest
                   and plan["deployment"]["ports"] == ports and len(plan["units"]) == len(ROLES)
                   and "failed_start" not in plan,
                   "completed update differs from commissioned Taira network")
        active_commit = plan["commit"]
        daemon = RUNTIME / f"release-{active_commit}-{plan['operation']}/bin/iroha3d_taira"
        guest.need(guest.native_digest(daemon) == guest.artifact_identity(plan["artifacts"])[0][2],
                   "updated Taira executable differs from the completed update")

    guest.ROLES, guest.PORTS, guest.NETWORK = ROLES, tuple(ports), network
    guest.STATE_ROOT, guest.KURA_HASH_JOURNAL = STATE, journal
    heights = []
    for i, (role, row, final, raw) in enumerate(zip(
            ROLES, inventory["validators"], final_units, units, strict=True)):
        selected = CONFIG / role / "releases" / release
        current = CONFIG / role / "current"
        unit = unit_path(role)
        original = raw
        if plan is not None:
            guest.need(raw.count(os.fsencode(daemon)) == 1
                       and plan["units"][i]["role"] == role
                       and plan["units"][i]["after_sha256"] == hashlib.sha256(raw).hexdigest(),
                       "updated Taira unit differs from the completed update")
            original = raw.replace(os.fsencode(daemon), os.fsencode(current / "bin/iroha3d_taira"))
        guest.need(row["slug"] == final["validator"] == role and row["service_root"] == str(current.parent)
                   and row["state_root"] == str(STATE / role) and row["systemd_unit"] == unit.name
                   and hashlib.sha256(original).hexdigest() == final["sha256"],
                   f"{role} does not match the commissioned Taira validator")
        artifacts = {item["role"]: item for item in row["artifacts"]}
        guest.need(len(artifacts) == len(row["artifacts"]), "ambiguous commissioning artifacts")
        for name, path in (("iroha3d", selected / "bin/iroha3d_taira"),
                           ("genesis", selected / "genesis/genesis.json"),
                           ("genesis_hash", selected / "genesis/genesis.sha256")):
            item = artifacts[name]
            guest.need(item["remote_path"] == str(path) and item["source_commit"] == release
                       and item["size"] == guest.stamp(path)[6] and item["sha256"] == guest.native_digest(path),
                       f"{role} commissioned {name} differs")
        guest.need(artifacts["genesis_hash"]["sha256"] == hashlib.sha256((genesis + "\n").encode()).hexdigest()
                   and guest.native_kura_hash(role, 1) == genesis, f"{role} retained genesis differs")
        state = guest.systemd(unit.name)
        executable = daemon or selected / "bin/iroha3d_taira"
        guest.need(state["ActiveState"] == "active" and state["SubState"] == "running"
                   and state["ControlPID"] == "0" and int(state["MainPID"]) > 0
                   and os.readlink(f"/proc/{int(state['MainPID'])}/exe") == str(executable),
                   f"{role} is not running the commissioned release")
        heights.append(guest.public_identity(i, expected_commit=active_commit)["height"])
        guest.public_probe(i, "/readyz")
        guest.need(state == guest.systemd(unit.name) and os.readlink(current) == str(selected)
                   and native.public_record(unit, owner=0, limit=128 * 1024) == raw,
                   f"{role} changed during Taira commissioning recovery")
    return proof, heights


def installation(network_id, ports, renderer_sha256):
    """Recover a native genesis installation or a completed maintained update."""
    selectors = [os.path.lexists(CONFIG / role / "current") for role in ROLES]
    if not any(selectors):
        vacant()
        check_free_ports(ports)
        return {"action": "initialize"}
    guest.need(all(selectors), "mixed validator selectors. Reconcile the current deployment first")
    rows, daemons, units = [], {}, []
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
        units.append(raw)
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
            op = match.groups()
            manifest = unit_manifest(raw, index) if network_id is None else None
        rows.append((target.name, Path(cmd[2]).name, journals[0], op, manifest))
    guest.need(len(set(rows)) == 1, "the four validator installations disagree")
    config_release, config_filename, journal, op, manifest = rows[0]
    plan = None
    if op is not None:
        commit, attempt = op
        retained = RUNTIME / attempt
        private_dir(retained)
        plan = guest.retained_public_record(retained, "intent.json")
        done = guest.retained_public_record(retained, "result.json")
        guest.need(plan["commit"] == done["commit"] == commit and plan["operation"] == attempt
                   and done["runtime_update_complete"] is True and done["state_preserved"] is True,
                   "installed release has no matching completed update. Reconcile the attempt first")
    evidence = {}
    if network_id is None:
        proof, heights = commissioning(manifest, config_release, ports, journal, units, plan)
        evidence["commissioning"] = proof
        network_id = proof["network_id"]
    base = dict(provider="ovh", runtime_root=str(RUNTIME), config_root=str(CONFIG), state_root=str(STATE),
                roles=list(ROLES), config_release=config_release, network_id=network_id, public_origin=ORIGIN)
    if op is not None:
        guest.need(plan["network_id"] == done["network_id"] == network_id
                   and all(plan["deployment"].get(k) == v for k, v in base.items())
                   and plan["deployment"].get("config_filename", "config.toml") == config_filename
                   and plan["deployment"].get("kura_hash_journal", JOURNALS[1]) == journal,
                   "installed release has no matching completed update. Reconcile the attempt first")
        return {"action": "resume", "plan": plan, **evidence}
    if not evidence:
        guest.ROLES, guest.PORTS, guest.NETWORK = ROLES, tuple(ports), network_id
        heights = [guest.public_identity(i, expected_commit=config_release)["height"] for i in range(4)]
    base.update(schema="taira.runtime-deployment.v2", config_filename=config_filename,
                kura_hash_journal=journal, genesis_manifest=manifest, ports=ports,
                replay_floor=min(heights), renderer_sha256=renderer_sha256,
                current=dict(kind="observed-installation", commit=config_release, daemons=daemons))
    return {"action": "adopt", "deployment": base, **evidence}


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
    # Catalog8 predates the lock directories. A complete set of native
    # selectors permits locked inspection on a shared host, never a reset.
    catalog8 = any(os.path.lexists(UNITS / name) for name in CATALOG_UNITS)
    if catalog8 and not all(os.path.lexists(CONFIG / role / "current") for role in ROLES):
        return {"action": "catalog8-occupied"}
    request = {"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}
    with guest.deployment_locks(request):
        observed = installation(network_id, ports, renderer_sha256)
        guest.need(not catalog8 or observed["action"] in ("adopt", "resume"),
                   "shared Taira installation changed during inspection")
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
        require_catalog8_absent()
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


def initialize(commit, result_sha, operation, digests, decision=None, base_port=OVH_BASE_PORT):
    """Initialize only independently verified vacant seats."""
    guest.need(decision is None, "replay incompatibility cannot authorize empty genesis")
    ports = api_ports(base_port)
    origins = OVH_PUBLIC_ORIGINS if base_port == OVH_BASE_PORT else None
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
    from taira_deploy_genesis import ALTERNATE_P2P_PORT, prepare_genesis
    from taira_deploy_reset import check_vacant, deploy_reset

    vacant()
    check_vacant(custody)
    output.mkdir(mode=0o700)
    manifest = output / "source-manifest.json"
    with manifest.open("xb") as out, (output / "source-manifest.stderr").open("xb") as err:
        subprocess.run([bins / "iroha", "taira", "public-reset", "source-manifest", "--source-root", source],
                       cwd=source, stdin=subprocess.DEVNULL, stdout=out, stderr=err, check=True)
    with (output / "deployment.log").open("x") as log, contextlib.redirect_stdout(log):
        genesis = prepare_genesis(output, bins, commit, Path("/private/runtime/taira-inrou-canary"), manifest,
                                  base_port=base_port, public_origins=origins)
        # Genesis preparation can outlast the original systemd observation.
        require_catalog8_absent()
        check_free_ports(ports, 1337 if base_port == 8080 else ALTERNATE_P2P_PORT)
        report = deploy_reset(output, bins, commit, genesis, manifest, custody, apply=True)
    guest.need("previous_network_id" not in report and "bpng_archive" not in report
               and report["completed"] is True and report["commit"] == commit
               and report["network_id"] == genesis["network_id"] and report["qualification_scope"] == "full_inrou",
               "native coordinator did not prove full Taira deployment")
    result = {key: report[key] for key in ("completed", "commit", "network_id", "qualification_scope")}
    return result
