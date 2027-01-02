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

RUNTIME = Path("/data/taira-kusd/private/runtime/taira-public-reset")
CONFIG = Path("/data/taira-kusd/srv/taira")
STATE = Path("/data/taira-kusd/var/lib/taira")
UNITS = Path("/etc/systemd/system")
ROLES = tuple(f"taira-validator-{index}" for index in range(1, 5))
CATALOG_ROOT = Path("/srv/bpng-poc/network-candidates")
CATALOG_SEATS = (2, 4, 3, 1)
PROC = Path("/proc")
CATALOG_UNITS = tuple(f"taira-public-catalog8-validator-{index}.service" for index in range(1, 5))
CATALOG_BASE_PORT = 18880
JOURNALS = ("storage/blocks/canonical/blocks.hashes", "storage/kura/blocks/canonical/blocks.hashes")
# Other applications already occupy ports 8081 through 8083 on this host.
OVH_BASE_PORT = 25880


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
    return UNITS / (role.replace("taira-validator-", "taira-kusd-validator-", 1) + ".service")


def require_catalog8_absent():
    """Reject both installed and still loaded Catalog8 units before any reset."""
    for name in CATALOG_UNITS:
        guest.need(not os.path.lexists(UNITS / name), f"{name} occupies Taira")
        loaded = guest.command(["/usr/bin/systemctl", "show", "--property=LoadState",
                                "--value", name], timeout=15, allowed_exit_codes=(0, 4))
        guest.need(loaded.strip() == b"not-found", f"{name} already has a systemd definition")


def catalog8_unit(name):
    """Read public systemd properties only. Permit the existing memory limit drop-in."""
    keys = ("Id", "LoadState", "ActiveState", "SubState", "MainPID", "ControlPID", "InvocationID",
            "FragmentPath", "DropInPaths", "NeedDaemonReload", "Job", "User", "WorkingDirectory",
            "RootDirectory", "RootImage", "BindPaths", "BindReadOnlyPaths", "PrivateMounts")
    raw = guest.command(["/usr/bin/systemctl", "show", "--all", *["--property=" + k for k in keys], name],
                        timeout=15)
    props = dict(line.split("=", 1) for line in raw.decode().splitlines())
    drop = UNITS.with_name("system.control") / (name + ".d/50-MemoryMax.conf")
    guest.need(set(props) == set(keys) and props["Id"] == name and props["LoadState"] == "loaded"
               and props["ActiveState"] == "active" and props["SubState"] == "running"
               and props["ControlPID"] == "0" and int(props["MainPID"]) > 0
               and re.fullmatch("[0-9a-f]{32}", props["InvocationID"]) and props["User"] in ("root", "")
               and props["FragmentPath"] == str(UNITS / name) and props["DropInPaths"] in ("", str(drop))
               and props["NeedDaemonReload"] == props["PrivateMounts"] == "no"
               and not any(props[k] for k in ("Job", "RootDirectory", "RootImage", "BindPaths"))
               and not any(str(p) in props["BindReadOnlyPaths"] for p in (CONFIG, STATE, RUNTIME)),
               f"unexpected Catalog8 service binding for {name}")
    guest.stamp(UNITS / name)
    if props["DropInPaths"]:
        guest.stamp(drop)
    return props


def catalog8_mounts(process, base=None, index=None):
    """Reject filesystem aliases between the retained BPNG service and the native roots."""
    import taira_retry as native

    # Catalog8 masks the three other seats and its runtime signer directory
    # inside this peer's namespace, and binds this seat's own writable paths onto
    # themselves. The host has no such exceptions.
    masks, own = set(), set()
    if base is not None:
        seat = base / f"beacon/seat-{CATALOG_SEATS[index]}"
        own = {seat, seat / "live.toml", seat / "iroha-global-beacon-partial-signer-v1.norito",
               base / f"network/runtime/taira-runtime-signers/peer{index}.private_key",
               base / f"network/state/peer{index}", base / f"network/storage/peer{index}",
               base / f"network/storage/peer{index}-sumeragi-bodies"}
        masks.add((Path("/"), base / "network/runtime/taira-runtime-signers"))
        for i, seat in enumerate(CATALOG_SEATS):
            if i != index:
                for path in (f"beacon/seat-{seat}", f"network/state/peer{i}", f"network/storage/peer{i}",
                             f"network/storage/peer{i}-sumeragi-bodies"):
                    masks.add((Path("/systemd/inaccessible/dir"), base / path))
    mounts = guest.read_bounded_proc(process / "mountinfo", 4 * 1024**2)
    for device, source, target in native._retire_mount_rows(mounts):
        if source == target == Path("/") or (source, target) in masks:
            continue
        if source == target and target in own and device == target.lstat().st_dev:
            continue
        for root in (CONFIG, STATE, RUNTIME, CATALOG_ROOT):
            guest.need(not (target.is_relative_to(root) or root.is_relative_to(target)
                            or source.is_relative_to(root)), "Catalog8 mount overlaps a deployment root")


def catalog8_peer(index, name):
    """Bind one original running peer to its own binary, working directory and held Kura store."""
    props = catalog8_unit(name)
    pid = int(props["MainPID"])
    process = PROC / str(pid)
    cwd = Path(props["WorkingDirectory"])
    base = cwd.parents[2]
    peer = f"peer{index}"
    guest.need(base.parent == CATALOG_ROOT and re.fullmatch("[A-Za-z0-9][A-Za-z0-9_-]{0,127}", base.name)
               and cwd == base / "network/state" / peer and os.readlink(process / "cwd") == str(cwd)
               and guest.stamp(process, True)[3] == 0 and os.readlink(process / "root") == "/",
               f"unexpected Catalog8 working directory for {name}")
    catalog8_mounts(process, base, index)
    executable = Path(os.readlink(process / "exe"))
    release = re.fullmatch("([0-9a-f]{40})-([0-9a-f]{64})", executable.parents[1].name)
    config = base / f"beacon/seat-{CATALOG_SEATS[index]}/live.toml"
    argv = [str(executable), "--config", str(config), "--sora", ""]
    guest.need(release and executable == base / "releases" / release[0] / "bin/iroha3d_taira"
               and guest.read_bounded_proc(process / "cmdline", 4096) == "\0".join(argv).encode()
               and os.path.samefile(process / "exe", executable) and guest.native_digest(executable) == release[2],
               f"unexpected Catalog8 executable or launch parameters for {name}")
    guest.stamp(cwd, True)
    guest.stamp(config)
    storage = base / "network/storage"
    lock = storage / peer / ".kura.lock"
    guest.stamp(lock)
    held = False
    with os.scandir(process / "fd") as descriptors:
        for count, fd in enumerate(descriptors):
            guest.need(count < 65536, "unbounded Catalog8 descriptors")
            try:
                target = os.readlink(fd.path)
            except FileNotFoundError:
                continue  # Transient sockets can close during the census.
            guest.need(not any(Path(target).is_relative_to(root) for root in (STATE, CONFIG, RUNTIME)),
                       "Catalog8 process references a native Taira path")
            if target == str(lock) and os.path.samefile(fd.path, lock):
                held = True
    guest.need(held, f"Catalog8 peer {index} does not hold its own Kura store")
    guest.STATE_ROOT = storage
    guest.need(guest.native_kura_hash(peer, 1) == guest.ORIGINAL_TAIRA[5:69].lower(),
               "Catalog8 retained genesis differs")
    guest.public_identity(index, expected_commit=release[1])
    guest.need(catalog8_unit(name) == props, "Catalog8 process changed during observation")
    return [str(base), release[0], pid, props["InvocationID"]]


def retained_catalog8():
    """Prove that the complete original network runs apart from the native seats."""
    missing = [name for name in CATALOG_UNITS if not os.path.lexists(UNITS / name)]
    guest.need(not missing, "the original BPNG network must keep running, but its unit files are missing: "
               + ", ".join(missing))
    catalog8_mounts(PROC / "self")
    # The probe and Kura readers normally use the native deployment's coordinates.
    names = ("ROLES", "PORTS", "NETWORK", "STATE_ROOT", "KURA_HASH_JOURNAL")
    saved = {name: getattr(guest, name, None) for name in names}
    try:
        guest.ROLES = tuple(f"peer{i}" for i in range(4))
        guest.PORTS, guest.NETWORK = guest.ORIGINAL_PORTS, guest.ORIGINAL_TAIRA
        guest.KURA_HASH_JOURNAL = "blocks/canonical/blocks.hashes"
        rows = [catalog8_peer(i, name) for i, name in enumerate(CATALOG_UNITS)]
    finally:
        for name, value in saved.items():
            setattr(guest, name, value)
    guest.need(len({tuple(row[:2]) for row in rows}) == 1 and len({row[2] for row in rows}) == 4,
               "inconsistent Catalog8 cohort")
    return rows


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
    routes = nginx_routes(before, api_ports(CATALOG_BASE_PORT))
    guest.need(all(row in after for row in routes),
               "the candidate edge configuration drops or changes a route of the original BPNG network")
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
    require_catalog8_absent()
    require_empty_seats()


def require_empty_seats():
    """Verify all four isolated service, data, guard and systemd paths."""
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
               and inventory["beacon_bootstrap"] is None and inventory["pq_bootstrap"] is not None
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
    retained = inventory["pq_bootstrap"]["genesis_manifest"]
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
    for i, (role, row, seat, raw) in enumerate(zip(
            ROLES, inventory["validators"], inventory["pq_bootstrap"]["seats"], units, strict=True)):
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
        guest.need(row["slug"] == seat["validator"] == role and row["service_root"] == str(current.parent)
                   and row["state_root"] == str(STATE / role) and row["systemd_unit"] == unit.name
                   and hashlib.sha256(original).hexdigest() == row["systemd_unit_sha256"],
                   f"{role} does not match the commissioned Taira validator")
        # The installer moved the keys of the validator. They exist once, and none is left in the attempt.
        kept = STATE / role / "pq-finality"
        private_dir(kept)
        guest.need(not os.path.lexists(seat["source_path"])
                   and guest.native_digest(kept / "pins.norito") == seat["pins_sha256"],
                   f"{role} has other keys than the commissioned Taira validator, or a second copy of them")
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
                   and Path(cmd[2]).name == "config.toml", "unknown Taira service command")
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


def validate_public_receipt(report, network_id, algorithms):
    """Bind the native Applied receipts to every algorithm the validators admit."""
    guest.need(isinstance(algorithms, list) and algorithms and all(isinstance(a, str) and a for a in algorithms)
               and len(set(algorithms)) == len(algorithms), "missing or repeated public signing algorithms")
    guest.need(isinstance(report, dict) and report.get("network_id") == network_id and report.get("account"),
               "public verification used the wrong network or omitted its account")
    token, contract = report.get("token"), report.get("contract")
    guest.need(isinstance(token, dict) and token.get("definition")
               and isinstance(token.get("registered_by"), str) and token["registered_by"]
               and token["registered_by"] != report["account"]
               and type(token.get("registration_height")) is int and token["registration_height"] > 0
               and isinstance(token.get("transfers"), dict) and set(token["transfers"]) == set(algorithms),
               "incomplete token, SCCP or signing evidence")
    guest.need(isinstance(contract, dict) and contract.get("address") and type(contract.get("read")) is int
               and contract["read"] > 0, "missing contract state readback")
    hashes = [*token["transfers"].values(), token.get("create"), token.get("mint"), token.get("sccp"),
              contract.get("deploy"), contract.get("call")]
    guest.need(all(isinstance(h, str) and re.fullmatch("[0-9a-f]{64}", h) for h in hashes)
               and len(set(hashes)) == len(hashes),
               "missing or reused public transaction hash")
    affine = report.get("ram_lfe_affine")
    guest.need(isinstance(affine, dict) and affine.get("network_id") == network_id
               and affine.get("production_qualified") is False
               and all(isinstance(affine.get(k), str) and re.fullmatch("[0-9a-f]{64}", affine[k])
                       for k in ("challenge", "profile_identity"))
               and isinstance(affine.get("output"), list) and len(affine["output"]) == 32
               and all(type(v) is int and 0 <= v <= 256 for v in affine["output"])
               and type(affine.get("output_level")) is int and affine["output_level"] >= 0
               and type(affine.get("galois_applications")) is int and affine["galois_applications"] > 0,
               "missing or invalid public RAM-LFE affine result")


def verify_public(cli, network_id, algorithms):
    """Use the verified Linux CLI without a client file, signing key, or inherited credentials."""
    guest.need(network_id not in (guest.ORIGINAL_TAIRA, guest.REPLACEABLE_TAIRA),
               "refusing a public exercise on a retired Taira network")
    for i, role in enumerate(ROLES):
        caps = guest.public_get(i, "/v1/accounts/capabilities")
        names = caps.get("allowed_signing")
        guest.need(caps.get("network_id") == network_id and caps.get("network_prefix") == 369
                   and isinstance(names, list) and names and all(isinstance(a, str) and a for a in names)
                   and sorted(algorithms) == sorted(names),
                   f"public account policy differs on {role}")
    # stderr goes to the controller's private verify.stderr, including the failed operation.
    # Never retry a write after an ambiguous reply. A new run uses entirely new accounts.
    child = subprocess.run([str(cli), "taira", "verify-public", "--network-id", network_id,
                            "--public-root", guest.public_origin(network_id)],
                           cwd="/", stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                           env={"LC_ALL": "C", "PATH": guest.ENV["PATH"]}, timeout=900, check=True)
    guest.need(len(child.stdout) <= 65_536, "public verification receipt exceeds bound")
    report = json.loads(child.stdout)
    validate_public_receipt(report, network_id, algorithms)
    return {"algorithms": algorithms, "public_nexus": report}


def verify_running(network_id, ports, renderer_sha256, commit, digests, algorithms=None):
    """Verify the release under lock before any ordinary-user activity."""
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
        result = {"commit": commit, "network_id": network_id, "verified": True}
        if algorithms is not None:
            result.update(verify_public(directories[0] / "iroha", network_id, algorithms))
        return result


def inspect_host(network_id, ports, renderer_sha256, commit, commission=None, resume=None, reconcile=False):
    """Hold deployment locks for the entire selection, including vacancy checks."""
    import taira_kusd_commission as dual
    guest.need(ports == dual.PORTS and network_id not in (guest.ORIGINAL_TAIRA, guest.REPLACEABLE_TAIRA),
               "the approved isolated profile is required")
    if commission is not None:
        guest.need(network_id is None, "an installed ledger cannot use commissioning")
        build = json.loads(commission["raw"])["observation"]["plan"]["build_receipt_sha256"]
        with guest.deployment_locks({"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}):
            before = dual.inspect(commission, commit, build)
            selection = dual.packet(commission, commit, build)
            if reconcile:
                guest.need(resume is not None, "reconciliation requires a previous attempt")
                require_empty_seats()
                check_free_ports(ports, 25337)
                result = dual.negative(selection, resume, RUNTIME)
                dual.recheck(commission, commit, build, before)
                require_empty_seats()
                guest.need(result == dual.negative(selection, resume, RUNTIME), "attempt changed")
                return result
            if resume is not None:
                guest.need(all(os.path.lexists(CONFIG / role / "current") for role in ROLES),
                           "incomplete commissioning. Reconcile using the native journal only")
                record = installation(None, ports, renderer_sha256)
                dual.validate_recovery(record, selection, commit, resume)
                dual.recheck(commission, commit, build, before)
                return record
            dual.start_only(selection)
            require_empty_seats()
            check_free_ports(ports, 25337)
            return {"action": "initialize"}
    guest.need(network_id is not None and resume is None, "unanchored seats require a bound attempt")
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


def retire_rollback(ports, commit, commission, resume):
    """Clear the seats of one applied attempt that the native program rolled back completely."""
    import taira_deploy_reset as reset
    import taira_kusd_commission as dual
    guest.need(ports == dual.PORTS and commission and resume, "the approved isolated profile is required")
    build = json.loads(commission["raw"])["observation"]["plan"]["build_receipt_sha256"]
    with guest.deployment_locks({"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}):
        before = dual.inspect(commission, commit, build)
        selection = dual.packet(commission, commit, build)
        inventory, journal, result = dual.rolled_back(selection, resume, RUNTIME)
        reset.retire_rolled_back(inventory, journal, RUNTIME / resume["operation"])
        require_empty_seats()
        check_free_ports(ports, 25337)
        dual.recheck(commission, commit, build, before)
        guest.need((inventory, journal, result) == dual.rolled_back(selection, resume, RUNTIME), "attempt changed")
        return result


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


def approved_predecessor(replacement, ports, renderer_sha256):
    """Identify the one network the owner agreed to replace, from host evidence alone.

    Both cohorts must be healthy. The native coordinator archives the four complete state
    directories. It restores the predecessor if a step up to the edge check fails.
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
        neighbors = retained_catalog8()
        guest.ROLES, guest.STATE_ROOT = ROLES, STATE
        guest.KURA_HASH_JOURNAL = deployment["kura_hash_journal"]
        tips = []
        for role in ROLES:
            height = guest.stamp(STATE / role / guest.KURA_HASH_JOURNAL)[6] // 32
            tips.append(dict(role=role, kura_tip=dict(height=height, hash=guest.native_kura_hash(role, height))))
    decision = dict(schema="taira.owner-replacement.v1", decision="approved", tips=tips, **replacement)
    return deployment, decision, neighbors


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
                            for name in ("owner-decision.json", "bpng-capture.json"))
        decision, neighbors = started["decision"], started["catalog8"]
        guest.need(deployment["genesis_manifest"] == str(output / "network/genesis.json")
                   and proof["commit"] == replacement["commit"]
                   and all(decision.get(key) == value for key, value in replacement.items())
                   and capture["previous_network_id"] == replacement["network_id"] != proof["network_id"],
                   "the running Taira network does not come from this replacement")
        archive = history.verify_archive(output, capture, proof["network_id"])
    return dict(completed=True, commit=proof["commit"], network_id=proof["network_id"],
                qualification_scope="full_inrou", decision=decision, bpng_archive=archive,
                catalog8_undisturbed=catalog8_undisturbed(neighbors))


def catalog8_undisturbed(neighbors):
    """Completion is already durable. Report a disturbed neighbor instead of hiding the new network."""
    try:
        return retained_catalog8() == neighbors
    except (OSError, RuntimeError, ValueError, LookupError, subprocess.SubprocessError):
        return False


def imported_release(commit, result_sha, digests):
    """Check the transferred programs and source again. Python orchestration comes only from there afterwards."""
    imported = RUNTIME / f"release-import-{commit}-{result_sha}"
    source, bins = imported / "source/source", imported / "artifacts/bin"
    guest.stamp(imported / "completed.json")
    guest.need(set(digests) == {name for name, _ in guest.UPDATE_BINARIES}, "incomplete signed release")
    for name, digest in digests.items():
        guest.need(guest.native_digest(bins / name) == digest, f"imported {name} changed after transfer")
    # The release controller already verified the imported Git graph. Recheck
    # its commit and the worktree before importing its Python orchestration.
    # The import leaves an index without sizes and times, so this status reads every file again.
    git = ["/usr/bin/git", "--no-replace-objects", "-C", source]
    guest.need(guest.command([*git, "rev-parse", "HEAD"]).strip() == commit.encode()
               and not guest.command([*git, "status", "--porcelain", "--untracked-files=all"], timeout=300),
               "imported signed source changed after transfer")
    os.chdir(source)
    sys.path.insert(0, str(source / "scripts"))


def ready(commit, result_sha, digests, base_port, commission):
    """Everything that can refuse a founding before its genesis. It reads only.

    The controller asks for it right before it records the attempt, when a refusal still costs nothing. The worker
    asks for it again, because nothing holds the host between the two.
    """
    import taira_kusd_commission as dual
    ports = api_ports(base_port)
    with guest.deployment_locks({"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}):
        selection = dual.packet(commission, commit, result_sha)
        imported_release(commit, result_sha, digests)
        from taira_deploy_reset import check_programs, check_vacant, check_vote_carriers
        check_programs(RUNTIME / f"release-import-{commit}-{result_sha}/artifacts/bin")
        check_vote_carriers()
        initial = dual.inspect(commission, commit, result_sha)
        require_empty_seats()
        check_vacant(RUNTIME / "authority", ports, selection)
        check_free_ports(ports, 25337)
    return initial


def initialize(commit, result_sha, operation, digests, decision=None, base_port=OVH_BASE_PORT,
               replacement=None, commission=None):
    """The additional controller never installs over an occupied network."""
    import taira_kusd_commission as dual
    guest.need(replacement is None and decision is None and commission is not None and
               base_port == OVH_BASE_PORT, "new reviewed sidecar seats only")
    selection = dual.packet(commission, commit, result_sha)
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
    manifest = output / "source-manifest.json"
    with contextlib.ExitStack() as handles:
        # The folder and its log come before every check. The worker holds the log to its end, so a refusal below is a
        # stop that reconciliation can prove. Without a folder, only the end of the review would prove it.
        # The locks serialize this start with terminal nonapplication. A late transport must revalidate expiry here.
        with guest.deployment_locks({"deployment": {"provider": "ovh", "runtime_root": str(RUNTIME)}}):
            dual.start_founding(selection)
            output.mkdir(mode=0o700)
            log = handles.enter_context((output / "deployment.log").open("x"))
            fcntl.flock(log, fcntl.LOCK_EX | fcntl.LOCK_NB)
        handles.enter_context(contextlib.redirect_stdout(log))
        deployment = None
        if replacement is None:
            initial = ready(commit, result_sha, digests, base_port, commission)
        else:
            imported_release(commit, result_sha, digests)
            from taira_deploy_history import capture, verify_archive
            from taira_deploy_reset import check_occupied
            renderer = hashlib.sha256((source / "scripts/taira_validator_unit.py").read_bytes()).hexdigest()
            deployment, decision, neighbors = approved_predecessor(replacement, ports, renderer)
            guest.need(commit != deployment["current"]["commit"], "this release already runs on Taira")
            capability, *_ = check_occupied(custody, deployment)
            require_retained_routes(capability, custody)
        from taira_deploy_genesis import ALTERNATE_P2P_PORT, prepare_genesis
        from taira_deploy_reset import deploy_reset
        with manifest.open("xb") as out, (output / "source-manifest.stderr").open("xb") as err:
            subprocess.run([bins / "iroha", "taira", "public-reset", "source-manifest", "--source-root", source],
                           cwd=source, stdin=subprocess.DEVNULL, stdout=out, stderr=err, check=True)
        genesis = prepare_genesis(output, bins, commit, Path("/data/taira-kusd/private/runtime/taira-inrou-canary"), manifest,
                                  base_port=base_port, public_origins=origins,
                                  sccp_operator=selection["sccp_operator"])
        # Genesis preparation can outlast the original systemd observation.
        if deployment is None:
            guest.need(genesis["network_id"] not in (guest.ORIGINAL_TAIRA, guest.REPLACEABLE_TAIRA),
                       "new genesis cannot be either existing network")
            guest.need(ALTERNATE_P2P_PORT == 25337, "wrong P2P range")
            dual.recheck(commission, commit, result_sha, initial)
            require_empty_seats()
            check_free_ports(ports, ALTERNATE_P2P_PORT)
            report = deploy_reset(output, bins, commit, genesis, manifest, custody, apply=True,
                                  selection=selection, prior=initial, commission=commission)
            dual.recheck(commission, commit, result_sha, initial)
        else:
            guest.need(genesis["network_id"] != deployment["network_id"], "genesis identity did not change")
            retained = capture(output, deployment, decision)
            guest.need(retained_catalog8() == neighbors, "Catalog8 changed before the replacement")
            require_retained_routes(capability, custody)
            report = deploy_reset(output, bins, commit, genesis, manifest, custody, apply=True, deployment=deployment)
    guest.need(report.get("previous_network_id") == (deployment and deployment["network_id"])
               and "bpng_archive" not in report
               and report["completed"] is True and report["commit"] == commit
               and report["network_id"] == genesis["network_id"] and report["qualification_scope"] == "full_inrou",
               "native coordinator did not prove full Taira deployment")
    result = {key: report[key] for key in ("completed", "commit", "network_id", "qualification_scope")}
    if deployment is not None:
        result.update(decision=decision, catalog8_undisturbed=catalog8_undisturbed(neighbors),
                      bpng_archive=verify_archive(output, retained, report["network_id"]))
    return result
