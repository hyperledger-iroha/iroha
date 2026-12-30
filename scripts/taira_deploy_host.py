"""OVH host operations for deploy_taira. Only public units and receipts enter Python.

The controller sends this module and the existing guest verifier over the pinned
SSH route. Fresh installation runs from the authenticated release import.
"""
from __future__ import annotations

import ast
import contextlib
import fcntl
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
JOURNALS = ("storage/blocks/canonical/blocks.hashes", "storage/kura/blocks/canonical/blocks.hashes")
# Other applications already occupy ports 8081 through 8083 on this host.
OVH_BASE_PORT = 28880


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


def require_dedicated_validators():
    """Do not reset a shared installation. Only native Taira validator units are managed here."""
    pattern = "*taira*validator*.service"
    allowed = {unit_path(role).name for role in ROLES}
    observed = {path.name for path in UNITS.glob(pattern)}
    for command in ("list-unit-files", "list-units"):
        result = guest.command(["/usr/bin/systemctl", command, "--all", "--no-legend",
                                "--no-pager", "--plain", pattern], timeout=15)
        observed.update(line.split()[0] for line in result.decode().splitlines() if line.strip())
    guest.need(observed <= allowed, "unrecognized Taira validator systemd units occupy this host")


def nginx_statements(raw):
    """Parse nginx syntax into (words, children) rows. Comments, white space and quotes carry no meaning."""
    token = re.compile(r"""\s+|\#[^\n]*|("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|[{};]"""
                       r"""|(?!["'])(?:\$\{\w+\}|\\.|[^\s{};\\])+)""", re.DOTALL)
    text, position, words = raw.decode(), 0, ()
    stack = [[]]
    while position < len(text):
        match = token.match(text, position)
        guest.need(match, "unreadable public nginx configuration")
        position, word = match.end(), match[1]
        if word == "{":
            stack.append([])
            stack[-2].append((words, stack[-1]))
        elif word == "}":
            guest.need(len(stack) > 1 and not words, "unbalanced public nginx configuration")
            stack.pop()
        elif word == ";":
            stack[-1].append((words, None))
        elif word is not None:
            words += (word[1:-1] if word[0] in "\"'" else word,)
            continue
        else:
            continue
        words = ()
    guest.need(len(stack) == 1 and not words, "incomplete public nginx configuration")
    return stack[0]


def nginx_words(statement):
    words, children = statement
    yield from words
    for child in children or ():
        yield from nginx_words(child)


def nginx_routes(statements, ports):
    """Select every statement that leads to a port, also through a named upstream or variable."""
    patterns, found = [rf":{port}(?!\d)" for port in ports], []
    while more := [row for row in statements if row not in found
                   and any(re.search("|".join(patterns), word) for word in nginx_words(row))]:
        found.extend(more)
        for words, _ in more:
            if words[0] == "upstream":
                patterns.append(rf"(?<![\w.-]){re.escape(words[1])}(?![\w.-])")
            elif words[0] != "server" and words[-1].startswith("$"):
                patterns.append(rf"\$\{{?{re.escape(words[-1][1:])}(?!\w)")
    return found


def nginx_server(statement):
    """Name the listeners of one server block with their parameters, and the host names that it answers."""
    rows = [words for words, nested in statement[1] if nested is None]
    return (sorted(words[1:] for words in rows if words[0] == "listen"),
            sorted(name for words in rows if words[0] == "server_name" for name in words[1:]))


def nginx_server_ports(statement):
    """Ports of one server block. Without a `listen` line or a port, nginx uses port 80."""
    result = set()
    for words in nginx_server(statement)[0] or [("80",)]:
        port = re.search(r"(?:^|:)(\d+)$", words[0])
        result.add(words[0] if words[0].startswith("unix:") else port[1] if port else "80")
    return result


def nginx_includes(statements):
    """Every `include` at any depth. The included file is not part of the comparison."""
    for words, children in statements:
        if words[:1] == ("include",):
            yield words
        yield from nginx_includes(children or ())


def require_retained_routes(capability, custody):
    """Reject an edge configuration whose cutover could change a public route of the original network.

    The cutover replaces one published nginx file. The candidate must keep

    - each statement of that file which leads to the original network,
    - the server blocks in their order, each with its listeners and host names. For one address nginx
      takes the first server with the requested name, and without a match its default server,
    - each setting outside the server and upstream blocks, because it applies to every site,
    - each setting outside the locations of a server that shares a port with the original network,
      because nginx takes connection settings such as the TLS protocols from the default server,
    - the included files, because this check does not read them.

    So a cutover can change upstreams, and the contents of servers that belong to Taira alone.

    TODO: Only a request through the public listeners can prove that the original network is
    reachable, and only the complete nginx configuration names a route in another file. The native
    edge owner keeps that configuration private. Let its publication helper compare the routes in
    `nginx -T` before and after the cutover, and report the result in the edge receipt.
    """
    import taira_retry as native

    published = capability["incumbent"]["claims"]["owned_publication"]["publication"]
    before = nginx_statements(native.public_record(published["file"]["path"], published["sha256"], limit=1024**2,
                                                   owner=published["file"]["identity"]["uid"]))
    after = nginx_statements(native.public_record(custody / "taira.conf", owner=0, limit=1024**2))
    routes = nginx_routes(before, guest.ORIGINAL_PORTS)
    guest.need(all(row in after for row in routes),
               "the candidate edge configuration drops or changes a route of the original public network")
    servers, candidates = ([row for row in rows if row[0] == ("server",)] for rows in (before, after))
    guest.need([nginx_server(row) for row in servers] == [nginx_server(row) for row in candidates],
               "the candidate edge configuration does not have the servers of the published one, in the same order "
               "with the same listeners and host names. Publish that change separately")
    shared = [[row for row in rows if row[0][:1] not in (("server",), ("upstream",))] for rows in (before, after)]
    ports = set().union(*(nginx_server_ports(row) for row in servers if row in routes))
    settings = [[[row for row in statement[1] if row[0][:1] != ("location",)] for statement in rows
                 if nginx_server_ports(statement) & ports] for rows in (servers, candidates)]
    guest.need(shared[0] == shared[1] and settings[0] == settings[1]
               and list(nginx_includes(before)) == list(nginx_includes(after)),
               "the candidate edge configuration changes an nginx setting or an included file that also applies to "
               "other sites. Publish that change separately")


def vacant():
    """Only independently provisioned, empty seats can enter fresh genesis."""
    require_dedicated_validators()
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
                roles=list(ROLES), config_release=config_release, network_id=network_id,
                public_origin=guest.public_origin(network_id))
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
            operation = plan["operation"]
        else:
            guest.need(observed["action"] == "adopt", "validators disappeared during deployment")
            deployment = observed["deployment"]
            guest.need(deployment["current"]["commit"] == commit, "release changed during deployment")
            directories = [CONFIG / role / "releases" / commit / "bin" for role in ROLES]
            executables = [directory / "iroha3d_taira" for directory in directories]
            operation = None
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
            guest.require_inrou_label(role, int(state["MainPID"]), commit, operation)
            guest.public_identity(i, expected_commit=commit, minimum_height=deployment["replay_floor"])
            guest.public_probe(i, "/readyz")
            guest.need(state == guest.systemd(unit), f"{role} changed during verification")
        return {"commit": commit, "network_id": network_id, "verified": True}


def inspect_host(network_id, ports, renderer_sha256, commit):
    """Hold deployment locks for the entire selection, including vacancy checks."""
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
    guest.need(deployment["provider"] == "ovh"
               and deployment["public_origin"] == guest.public_origin(plan["network_id"])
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
        require_dedicated_validators()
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


def verify_original_network(previous=None):
    """Check the original public Taira endpoints independently of the installation being replaced."""
    saved = {name: getattr(guest, name, None) for name in ("ROLES", "PORTS", "NETWORK")}
    try:
        guest.ROLES = tuple(f"public-{i}" for i in range(1, len(ROLES) + 1))
        guest.PORTS, guest.NETWORK = guest.ORIGINAL_PORTS, guest.ORIGINAL_TAIRA
        if previous is None:
            build = guest.public_get(0, "/status").get("build")
            guest.need(isinstance(build, dict), "original public Taira build missing")
            commit = build.get("git_commit_sha")
            floors = [1] * len(ROLES)
        else:
            commit, floors = previous["commit"], previous["heights"]
            guest.need(previous["network_id"] == guest.ORIGINAL_TAIRA,
                       "wrong original public Taira network")
        guest.need(isinstance(commit, str) and re.fullmatch("[0-9a-f]{40}", commit)
                   and isinstance(floors, list) and len(floors) == len(ROLES)
                   and all(type(height) is int and height > 0 for height in floors),
                   "invalid original public Taira build or heights")
        heights = [guest.public_identity(i, expected_commit=commit, minimum_height=floor)["height"]
                   for i, floor in enumerate(floors)]
        return dict(network_id=guest.ORIGINAL_TAIRA, commit=commit, heights=heights)
    finally:
        for name, value in saved.items():
            setattr(guest, name, value)


def approved_predecessor(replacement, ports, renderer_sha256):
    """Identify the one network the owner agreed to replace, from host evidence alone.

    The installed validators must be healthy and dedicated to this deployment. The native
    coordinator archives all four state directories and restores the predecessor on failure
    up to the edge check.
    """
    guest.need(replacement["network_id"] == guest.REPLACEABLE_TAIRA,
               "the owner approved an empty genesis for one other Taira network only")
    with guest.deployment_locks({"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}):
        observed = installation(None, ports, renderer_sha256)
        guest.need(observed["action"] in ("adopt", "resume")
                   and observed["commissioning"]["network_id"] == replacement["network_id"],
                   "the approved Taira network is not installed")
        if observed["action"] == "adopt":
            deployment = observed["deployment"]
        else:
            import taira_retry as native
            import taira_update as update
            root = RUNTIME / observed["plan"]["operation"]
            raw = native.public_record(root / "intent.json", owner=0, private=True)
            guest.need(native.decode(raw) == observed["plan"], "installed Taira update changed")
            deployment = update.successor_deployment(observed["plan"], raw, root)
        guest.need(deployment["ports"] == ports, "replacement must keep the four Torii ports")
        require_dedicated_validators()
        guest.ROLES, guest.STATE_ROOT = ROLES, STATE
        guest.KURA_HASH_JOURNAL = deployment["kura_hash_journal"]
        tips = []
        for role in ROLES:
            height = guest.stamp(STATE / role / guest.KURA_HASH_JOURNAL)[6] // 32
            tips.append(dict(role=role, kura_tip=dict(height=height, hash=guest.native_kura_hash(role, height))))
    decision = dict(schema="taira.owner-replacement.v1", decision="approved", tips=tips, **replacement)
    return deployment, decision


def attempt_runs(output):
    """Tell whether the process that started this attempt still holds the lock on its log."""
    try:
        log = (output / "deployment.log").open("rb")
    except FileNotFoundError:
        return False
    with log:
        try:
            fcntl.flock(log, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            return True
    return False


def replacement_outcome(operation, replacement, ports, renderer_sha256):
    """Report whether an earlier replacement completed, for the controller that lost its connection.

    The controller names the random operation that it started. The answer rests on the native
    completion receipt, the four running validators, the retained owner decision and the archived
    histories. A failed, rolled back or never started operation reports only that it did not complete.
    One that still runs is refused, so that no second attempt is prepared next to it.
    """
    import taira_deploy_history as history
    import taira_retry as native

    guest.need(re.fullmatch("cutover-[0-9a-f]{32}", operation), "invalid replacement operation")
    output = RUNTIME / operation
    with guest.deployment_locks({"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}):
        if (not os.path.lexists(output / "apply-started.json")
                or native.completed_attempt({"runtime_root": str(RUNTIME)}, output) is None):
            guest.need(not attempt_runs(output), f"the earlier replacement {operation} still runs on the host. "
                       "Wait until it ends, then run the same command again")
            return {"completed": False}
        observed = installation(None, ports, renderer_sha256)
        guest.need(observed["action"] in ("adopt", "resume"), "the completed replacement is not installed")
        deployment = observed["deployment"] if observed["action"] == "adopt" else observed["plan"]["deployment"]
        proof = observed["commissioning"]
        started, capture = (native.decode(native.public_record(output / name, owner=0, private=True))
                            for name in ("owner-decision.json", "history-capture.json"))
        decision = started["decision"]
        guest.need(deployment["genesis_manifest"] == str(output / "network/genesis.json")
                   and proof["commit"] == replacement["commit"]
                   and all(decision.get(key) == value for key, value in replacement.items())
                   and capture["previous_network_id"] == replacement["network_id"] != proof["network_id"],
                   "the running Taira network does not come from this replacement")
        archive = history.verify_archive(output, capture, proof["network_id"])
        guest.need(isinstance(started.get("original"), dict), "missing original public Taira observation")
        verify_original_network(started["original"])
    return dict(completed=True, commit=proof["commit"], network_id=proof["network_id"],
                qualification_scope="full_inrou", decision=decision, history_archive=archive)


def initialize(commit, result_sha, operation, digests, decision=None, base_port=OVH_BASE_PORT,
               replacement=None):
    """Initialize verified vacant seats, or replace the one network the owner approved."""
    guest.need(decision is None, "replay incompatibility cannot authorize empty genesis")
    guest.need(replacement is None or set(replacement) == {"network_id", "sccp_operator", "commit"}
               and replacement["commit"] == commit
               and re.fullmatch("ed0120[0-9A-F]{64}", replacement["sccp_operator"]),
               "invalid approved Taira replacement")
    ports = api_ports(base_port)
    origins = guest.RESET_VALIDATOR_ORIGINS if base_port == OVH_BASE_PORT else None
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
    from taira_deploy_reset import check_occupied, check_vacant, deploy_reset

    deployment = None
    if replacement is None:
        vacant()
        check_vacant(custody, ports)
    else:
        from taira_deploy_history import capture, verify_archive
        from taira_retry import write_public
        renderer = hashlib.sha256((source / "scripts/taira_validator_unit.py").read_bytes()).hexdigest()
        deployment, decision = approved_predecessor(replacement, ports, renderer)
        guest.need(commit != deployment["current"]["commit"], "this release already runs on Taira")
        capability, *_ = check_occupied(custody, deployment)
        require_retained_routes(capability, custody)
        original = verify_original_network()
    output.mkdir(mode=0o700)
    if replacement is not None:
        # The controller asks for this operation again if its connection ends early.
        write_public(output / "owner-decision.json", dict(decision=decision, original=original))
    manifest = output / "source-manifest.json"
    with (output / "deployment.log").open("x") as log, contextlib.redirect_stdout(log):
        # The kernel drops this lock with the process. `replacement_outcome` asks for it.
        fcntl.flock(log, fcntl.LOCK_EX)
        with manifest.open("xb") as out, (output / "source-manifest.stderr").open("xb") as err:
            subprocess.run([bins / "iroha", "taira", "public-reset", "source-manifest", "--source-root", source],
                           cwd=source, stdin=subprocess.DEVNULL, stdout=out, stderr=err, check=True)
        genesis = prepare_genesis(output, bins, commit, Path("/private/runtime/taira-inrou-canary"), manifest,
                                  base_port=base_port, public_origins=origins,
                                  **({} if replacement is None else {"sccp_operator": replacement["sccp_operator"]}))
        # Genesis preparation can outlast the original systemd observation.
        if deployment is None:
            require_dedicated_validators()
            check_free_ports(ports, 1337 if base_port == 8080 else ALTERNATE_P2P_PORT)
            report = deploy_reset(output, bins, commit, genesis, manifest, custody, apply=True)
        else:
            guest.need(genesis["network_id"] != deployment["network_id"], "genesis identity did not change")
            retained = capture(output, deployment, decision)
            require_dedicated_validators()
            require_retained_routes(capability, custody)
            verify_original_network(original)
            report = deploy_reset(output, bins, commit, genesis, manifest, custody, apply=True, deployment=deployment)
    guest.need(report.get("previous_network_id") == (deployment and deployment["network_id"])
               and "history_archive" not in report
               and report["completed"] is True and report["commit"] == commit
               and report["network_id"] == genesis["network_id"] and report["qualification_scope"] == "full_inrou",
               "native coordinator did not prove full Taira deployment")
    result = {key: report[key] for key in ("completed", "commit", "network_id", "qualification_scope")}
    if deployment is not None:
        result.update(decision=decision,
                      history_archive=verify_archive(output, retained, report["network_id"]))
        # Never move the controller pin on an unverified replacement. The retained operation
        # permits a read-only recheck via replacement_outcome if these probes fail.
        verify_original_network(original)
    return result
