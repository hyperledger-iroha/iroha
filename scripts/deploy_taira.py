#!/usr/bin/env python3
"""Build and deploy the signed Taira release. Run make deploy-taira from the checkout.

The first invocation remembers the approved build signer, tools and SSH paths
in a private directory outside Git. Later invocations need no options. Taira
can initialize vacant seats. Incompatible occupied seats require a separately
certified full-State transition and retain their original signed history. Each
ordinary deployment spends test XOR through freshly generated accounts.
"""
from __future__ import annotations

import argparse
import contextlib
import fcntl
import json
import os
from pathlib import Path
import re
import secrets
import stat
import subprocess
import sys
import threading

import taira_constants as constants
import taira_deploy_build as build
import taira_deploy_genesis as founding
import taira_deploy_host as host
from taira_deploy_history import BPNG
import taira_release as release
import taira_retry as retry
import taira_update as update

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
COMMISSION_MODULES = (
    'taira_kusd_capacity',
    'taira_kusd_mounts',
    'taira_kusd_incumbents',
    'taira_kusd_paired_inputs',
    'taira_kusd_custody',
    'taira_kusd_public_routes',
    'taira_kusd_original',
    'taira_kusd_commission',
)
CONTROLLERS = {
    *(name + ".py" for name in COMMISSION_MODULES),
    "deploy_taira.py", "taira_deploy_build.py", "taira_deploy_host.py",
    "taira_deploy_genesis.py", "taira_deploy_history.py", "taira_deploy_reset.py", "taira_release.py",
    "release_artifact_contract.py", "taira_cargo_cache.py", "taira_cargo_artifact.py",
    "taira_constants.py", "taira_retry.py", "taira_source_capture.py",
    "taira_release_transfer.py", "taira_update.py", "taira_update_guest.py",
    "taira_disk_capacity.py", "taira_validator_unit.py",
}
need = update.need


def progress(message):
    print(f"[Taira] {message}", file=sys.stderr, flush=True)


def read(path):
    return retry.decode(retry.public_record(path, private=True))


@contextlib.contextmanager
def controller_lock(directory):
    """One operator deployment at a time. Preserve all attempts, including failures."""
    need(directory.is_absolute() and directory.resolve() == directory and not directory.is_relative_to(ROOT),
         "select an absolute private state directory outside the checkout")
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = directory.lstat()
    need(info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o700,
         f"{directory} must belong to you and have mode 0700")
    fd = os.open(directory / "deploy.lock", os.O_RDWR | os.O_CREAT | os.O_NOFOLLOW, 0o600)
    try:
        info = os.fstat(fd)
        need(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid()
             and info.st_nlink == 1 and stat.S_IMODE(info.st_mode) == 0o600, "unsafe controller lock")
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield
    finally:
        os.close(fd)


def signed_sources(commit):
    """Verify even untracked/ignored controller files against the selected Git objects."""
    paths = {"scripts/" + name for name in CONTROLLERS}
    entries = [row for row in release.commit_entries(ROOT, commit).split(b"\0")
               if row and os.fsdecode(row.split(b"\t", 1)[1]) in paths]
    need(len(entries) == len(paths), "the signed commit must include the complete deployment command")
    release.source_snapshot(ROOT, b"\0".join(entries))
    need(not release.git(ROOT, "status", "--porcelain", "--untracked-files=normal"),
         "deploy from a clean signed optimizations checkout")


def pin_ovh(path, state):
    """Select only the provisioned host key from a local OpenSSH public file."""
    target = f"[{retry.OVH_HOST}]:{retry.OVH_PORT}".encode()
    keys = set()
    for line in retry.public_record(path).splitlines():
        fields = line.split()
        if len(fields) >= 3 and fields[:2] == [target, b"ssh-ed25519"]:
            keys.add(b" ".join(fields[:3]) + b"\n")
    need(len(keys) == 1, f"expected one provisioned OVH Ed25519 key in {path}")
    key = keys.pop()
    retry.validate_ovh_known_hosts(key)
    pin = state / "ovh_known_hosts"
    if not pin.exists():
        retry.write_public_bytes(pin, key)
    need(retry.public_record(pin, private=True) == key, "retained OVH key differs")
    return pin


def approve_settings(args, signer):
    """Discover public pins, requiring operator review only on initial setup or rotation."""
    state = args.state_dir
    settings = state / "operator.json"
    prior = read(settings) if settings.exists() else {}
    ssh = Path.home() / ".ssh"
    # The provisioned OVH login and the release signer can use different keys.
    # Retain the previous choice across runs. Never cycle through SSH identities.
    default_identity = next((key for key in (state / "ovh_ed25519", ssh / "ovh_ed25519") if key.is_file()),
                            ssh / "id_ed25519")
    identity = args.identity or Path(prior.get("identity", default_identity))
    retained = state / "ovh_known_hosts"
    default_hosts = retained if os.path.lexists(retained) else ssh / "known_hosts"
    pin = pin_ovh(args.known_hosts or Path(prior.get("known_hosts", default_hosts)), state)
    tools = build.inspect_build_tools()
    profile = dict(signer=signer, zig_sha256=tools["zig"][1], cargo_zigbuild_sha256=tools["cargo-zigbuild"][1],
                   identity=str(identity), known_hosts=str(pin),
                   edge_user=args.edge_user or prior.get("edge_user", "taira-kusd-edge"),
                   base_port=args.base_api_port if args.base_api_port is not None else
                   prior.get("base_port", host.OVH_BASE_PORT))
    if signer.startswith("SHA256:"):
        profile["controller_public_key"] = str(args.controller_public_key or
            prior.get("controller_public_key", ssh / "id_ed25519.pub"))
    need(identity.is_absolute() and identity.is_file(), "select an existing absolute SSH identity with --identity")
    need(profile["edge_user"] == "taira-kusd-edge", "dedicated edge account required")
    need(profile["base_port"] == host.OVH_BASE_PORT, "isolated validator ports required")
    host.api_ports(profile["base_port"])
    routes(profile)
    if prior != profile:
        progress("Check the release signer and tool hashes against your trusted copies.")
        for key, value in profile.items():
            print(f"  {key}  {value}", file=sys.stderr)
        need(sys.stdin.isatty() and input("Trust these Taira settings on this controller? [y/N] ").strip().lower()
             in ("y", "yes"), "operator settings were not approved. Run once interactively to review them")
        temporary = state / ("operator-" + secrets.token_hex(8))
        retry.write_public(temporary, profile)
        os.replace(temporary, settings)
        retry.sync_directory(state)
    return profile


def routes(profile):
    """Both effective accounts must share one independently pinned transport."""
    pin = profile["known_hosts"]
    base = ["/usr/bin/ssh", "-T", "-F", "/dev/null", "-p", retry.OVH_PORT, "-i", profile["identity"]]
    for value in ("BatchMode=yes", "IdentitiesOnly=yes", "ForwardAgent=no", "StrictHostKeyChecking=yes",
                  "ClearAllForwardings=yes", "GlobalKnownHostsFile=/dev/null", "UpdateHostKeys=no",
                  "VerifyHostKeyDNS=no", "ConnectTimeout=30", "UserKnownHostsFile=" + pin):
        base.extend(("-o", value))
    base.append(retry.OVH_DESTINATION)
    pins = [dict(path=pin, sha256=update.sha(retry.public_record(pin, private=True)))]
    guest = dict(argv=[*base, retry.OVH_VALIDATOR_COMMAND], pins=pins)
    command = f"/usr/bin/sudo -n -H -u {profile['edge_user']} -- /usr/bin/python3 -I -"
    edge = dict(argv=[*base, command], pins=pins)
    retry.validate_ovh_routes(guest, edge)
    return {"guest_ssh": guest, "edge_ssh": edge}


@contextlib.contextmanager
def repeat_progress(log):
    """Show the worker's own progress lines at this terminal while it runs. The rest stays in the private log."""
    ended = threading.Event()

    def repeat():
        rest = b""
        with log.open("rb") as lines:
            while True:
                last = ended.wait(1)
                *whole, rest = (rest + lines.read()).split(b"\n")
                for line in whole:
                    text = line.decode("utf-8", "replace")
                    if text.startswith("[Taira] ") and text.isprintable():
                        print(text, file=sys.stderr, flush=True)
                if last:
                    return
    reader = threading.Thread(target=repeat, daemon=True)
    reader.start()
    try:
        yield
    finally:
        ended.set()
        reader.join()


def remote(transport, attempt, name, function, *args):
    """Execute the checked host controller over the existing fixed OVH SSH route."""
    need(function in ("inspect_host", "ready", "initialize", "replacement_outcome", "verify_running", "retire_rollback"),
         "unsupported Taira host operation")
    # Commissioning evidence is data only. Use the signed controller's
    # verifier even when the installed release is an older revision.
    names = ["taira_update_guest"]
    if function == "inspect_host" and args[0] is None:
        names.extend(("taira_constants", "taira_retry"))
    elif function == "replacement_outcome":
        names.extend(("taira_constants", "taira_retry", "taira_deploy_history"))
    if function in ("inspect_host", "ready", "initialize"):
        names = ["taira_update_guest", "taira_constants", "taira_retry", *COMMISSION_MODULES]
    if function == "retire_rollback":
        names = ["taira_update_guest", "taira_constants", "taira_retry", *COMMISSION_MODULES, "taira_deploy_reset"]
    modules = {name: retry.public_record(HERE / (name + ".py")) for name in names}
    worker = retry.public_record(HERE / "taira_deploy_host.py")
    code = f"""import os,sys,types,json
os.umask(0o077)
sys.dont_write_bytecode=True
for name, source in {modules!r}.items():
    m=types.ModuleType(name)
    sys.modules[name]=m
    exec(compile(source,name+'.py','exec'),m.__dict__)
exec(compile({worker!r},'taira_deploy_host.py','exec'))
try:
    result = {function}(*{args!r})
except sys.modules["taira_update_guest"].PendingReset:
    result = dict(action="reset-pending")
print(json.dumps(result))
"""
    argv = retry.validate_ovh_guest(transport["guest_ssh"])
    result = attempt / (name + ".json")
    log = attempt / (name + ".stderr")
    with result.open("xb") as out, log.open("xb") as err:
        os.fchmod(out.fileno(), 0o600)
        os.fchmod(err.fileno(), 0o600)
        with repeat_progress(log):
            child = subprocess.run(argv, input=code.encode(), stdout=out, stderr=err,
                                   timeout={"inspect_host": 600, "ready": 900, "verify_running": 1200}.get(function))
    need(child.returncode == 0, f"{name} failed. Check {log} and the retained host attempt")
    response = read(result)
    need(response != {"action": "reset-pending"},
         "An unfinished signed reset still owns the Taira validators. "
         "Resume the original deployment before retrying. Keep its journal and owner record intact.")
    return response


def installation_record(observation, transport, attempt, network_id):
    """Materialize the exact held predecessor, without requiring any operator JSON."""
    action = observation["action"]
    if action == "adopt":
        record = observation["deployment"]
        need(record["current"]["kind"] == "observed-installation", "expected the initial cohort")
    else:
        need(action == "resume", "unknown Taira installation state")
        plan = observation["plan"]
        update.validate_update_plan_shape(plan)
        retry.write_public(attempt / "plan.json", plan)
        record = update.successor_deployment(plan, retry.public_record(attempt / "plan.json"), attempt)
    record.update(transport)
    update.validate_deployment(record)
    if network_id is None:
        proof = observation.get("commissioning", {})
        need(proof.get("commit") == record["config_release"]
             and re.fullmatch("[0-9a-f]{64}", proof.get("receipt_sha256", "")),
             "missing completed Taira commissioning evidence")
        network_id = constants.canonical_network_id(proof["network_id"])
    need(record["network_id"] == network_id and record["runtime_root"] == str(host.RUNTIME)
         and record["config_root"] == str(host.CONFIG) and record["state_root"] == str(host.STATE)
         and record["public_origin"] == host.guest.public_origin(network_id), "Taira network or installation root changed")
    retry.write_public(attempt / "deployment.json", record)
    return record


def local(script, arguments, attempt, phase):
    """Keep child evidence private. Never copy command lines or remote traces into errors."""
    output = attempt / (phase + ".log")
    with output.open("xb") as stream:
        child = subprocess.run([sys.executable, "-B", "-E", "-s", HERE / script, *arguments],
                               cwd=ROOT, stdin=subprocess.DEVNULL, stdout=stream, stderr=stream)
    if script == "taira_update.py" and phase == "update" and child.returncode == update.INCOMPATIBLE_EXIT:
        return child.returncode
    need(child.returncode == 0, f"{phase} failed. Check {output}")


def retained_renderer(record, state):
    """Use only the exact renderer pinned by the installed configuration."""
    expected = record["renderer_sha256"]
    # The controller retains this source even if the config commit has left Git.
    for path in state.glob("attempt-*/taira_validator_unit.py"):
        if not re.fullmatch(r"attempt-[a-f0-9]{24}", path.parent.name):
            continue
        try:
            return retry.public_record(path, expected, private=True)
        except (OSError, retry.RetryError):
            continue
    body = subprocess.check_output(["git", "--no-replace-objects", "show",
                                    record["config_release"] + ":scripts/taira_validator_unit.py"], cwd=ROOT)
    need(update.sha(body) == expected, "retained renderer does not match the config release")
    return body


def update_existing(record, candidate, attempt, *, signer):
    """Supply generated observations and invoke the maintained all-binary updater."""
    args = ["--deployment", attempt / "deployment.json"]
    extra = []
    if record["current"].get("kind") == "observed-installation":
        progress("Capturing the running validator identities")
        local("taira_update.py", [*args, "--observe-installation", "--output", attempt / "observed"],
              attempt, "observe")
        extra = ["--installed-observation", attempt / "observed/observation.json"]
    renderer = HERE / "taira_validator_unit.py"
    if update.sha(retry.public_record(renderer)) != record["renderer_sha256"]:
        # The renderer is public signed source. Never execute an arbitrary remote copy.
        path = attempt / "taira_validator_unit.py"
        retry.write_public_bytes(path, retained_renderer(record, attempt.parent))
        extra.extend(("--retained-renderer", path))
    progress(f"Staging and verifying all binaries, then updating four validators. Log in {attempt / 'update.log'}")
    outcome = local("taira_update.py", [*args, "--deploy", "--expected-signer", signer,
                                       "--prepared-result", candidate.result,
                                       "--output", attempt / "update", *extra], attempt, "update")
    if outcome == update.INCOMPATIBLE_EXIT:
        # A process status alone (including an SSH failure) never authorizes a reset.
        output = attempt / "update"
        need(read(output / "exit.json") == {"exit_code": 0}
             and not os.path.lexists(output / "next-deployment.json"), "ambiguous update completion")
        plan = read(output / "plan.json")
        decision = read(output / "stdout.json")
        need(plan["deployment"] == record, "replay used a different installation")
        host.validate_replacement(plan, decision, candidate.commit, update.sha(retry.public_record(candidate.result)),
                                  candidate.digests)
        return decision
    successor = update.validate_deployment(read(attempt / "update/next-deployment.json"))
    need(successor["current"]["commit"] == candidate.commit and successor["network_id"] == record["network_id"],
         "completed update differs from requested release")
    return None


def record_archive(attempt, operation, decision, network, archive, source=None):
    """Require a retained state for each seat covering at least its replayed tip."""
    prior = read((source or attempt) / "deployment.json")
    need(isinstance(archive, dict) and archive.get("status") == "archived"
         and archive.get("previous_network_id") == prior["network_id"] == decision["network_id"] != network
         and archive.get("previous_commit") == prior["current"]["commit"]
         and archive.get("journal") == prior.get("kura_hash_journal", host.JOURNALS[1])
         and archive.get("network_id") == network and archive.get("dataspace_id") == BPNG
         and archive.get("path") == str(host.RUNTIME / operation / "bpng-archive.json")
         and re.fullmatch("[a-z0-9_-]{32}", archive.get("authorization_nonce", ""))
         and isinstance(archive.get("validators"), list) and len(archive["validators"]) == len(host.ROLES),
         "replacement needs a distinct network and verified BPNG archive")
    for role, original, row in zip(host.ROLES, decision["tips"], archive["validators"], strict=True):
        guard = host.STATE / ".public-reset-control-v1" / role
        state = guard / "rollback" / archive["authorization_nonce"] / "state"
        before, tip = original["kura_tip"], row.get("tip", {})
        omitted = row.get("checkpoint_omissions")
        need(row.get("role") == original["role"] == role and row.get("state") == str(state)
             and type(tip.get("height")) is int and before["height"] <= tip["height"] < 2**64
             and re.fullmatch("[0-9a-f]{63}[13579bdf]", tip.get("hash", ""))
             and (tip["height"] > before["height"] or tip["hash"] == before["hash"])
             and type(omitted) is int and 0 <= omitted <= tip["height"],
             f"incomplete BPNG archive for {role}")
    path = attempt / "bpng-archive.json"
    retry.write_public(path, archive)
    progress(f"Archived the original signed history for BPNG. Receipt in {path}")
    if any(row["checkpoint_omissions"] for row in archive["validators"]):
        progress("Some block bodies were already absent at a checkpoint. See the receipt for counts by validator.")


def approved_replacement(args, commit):
    """Accept only the owner's recorded exception, named in full together with its SCCP operator."""
    if args.replace_network is None:
        need(args.sccp_operator_public_key is None, "--sccp-operator-public-key requires --replace-network")
        return None
    need(not args.preserve_ledger, "--preserve-ledger cannot replace a Taira network")
    need(constants.canonical_network_id(args.replace_network) == host.guest.REPLACEABLE_TAIRA,
         "the owner approved an empty genesis for one other Taira network only")
    need(re.fullmatch("ed0120[0-9A-F]{64}", args.sccp_operator_public_key or ""),
         "--replace-network requires the Ed25519 --sccp-operator-public-key of an account the owner controls")
    return dict(network_id=args.replace_network, sccp_operator=args.sccp_operator_public_key, commit=commit)


def completed_network(result, commit, *evidence):
    """Name the installed network only after the exact native completion."""
    need(isinstance(result, dict)
         and set(result) == {"completed", "commit", "qualification_scope", "network_id", *evidence}
         and result["completed"] is True and result["commit"] == commit
         and result["qualification_scope"] == "full_inrou", "native deployment did not complete")
    return constants.canonical_network_id(result["network_id"])


def accept_replacement(attempt, operation, replacement, result, source=None):
    """Check the owner decision and archive that the host retained for one operation."""
    network = completed_network(result, replacement["commit"], "decision", "bpng_archive", "catalog8_undisturbed")
    decision = result["decision"]
    need(isinstance(decision, dict) and all(decision.get(k) == v for k, v in replacement.items()),
         "the host replaced Taira under a different owner decision")
    record_archive(attempt, operation, decision, network, result["bpng_archive"], source)
    if result["catalog8_undisturbed"] is not True:
        progress("The original BPNG network changed during the replacement. Check its four validators now.")
    return network


def pin_replacement(state, previous, network):
    """Move the anchor from the replaced network to its proven successor in one step."""
    anchor = state / "network.json"
    need(read(anchor)["network_id"] == previous, "pinned network changed during deployment")
    following = state / ("network-" + secrets.token_hex(8))
    retry.write_public(following, {"network_id": network})
    os.replace(following, anchor)
    retry.sync_directory(state)


def recover_replacement(state, network, transport, attempt, inputs):
    """Finish a replacement that completed after this controller lost its connection.

    Only an operation that this controller itself started and recorded can move the anchor, and only
    from the one network that the owner agreed to replace. The host must prove the operation again.
    Any other change of the live network still stops at the inspection.
    """
    if network != host.guest.REPLACEABLE_TAIRA:
        return network, None
    for index, path in enumerate(sorted(state.glob("attempt-*/replacement.json"))):
        started = read(path)
        operation, replacement = started["operation"], started["replacement"]
        need(replacement["network_id"] == network, "recorded replacement names another network")
        progress(f"Checking the earlier replacement {operation}")
        result = remote(transport, attempt, f"recovery-{index}", "replacement_outcome", operation, replacement, *inputs)
        if result != {"completed": False}:
            network = accept_replacement(attempt, operation, replacement, result, path.parent)
            pin_replacement(state, replacement["network_id"], network)
            progress(f"The earlier replacement had completed. This controller now follows {network}")
            return network, replacement
    return network, None


def initialize(candidate, profile, transport, attempt, replacement=None, *, commission=None):
    """Transfer signed source and executables, then delegate fresh genesis to the native owner."""
    digest = update.sha(retry.public_record(candidate.result))
    import taira_kusd_commission as dual
    need(replacement is None and commission, "dedicated first installation only")
    dual.packet(commission, candidate.commit, digest)
    plan = dict(schema="taira.release-transfer.v1", provider="ovh", runtime_root=str(host.RUNTIME),
                controller_commit=candidate.commit, expected_commit=candidate.commit,
                controller_signer=profile["signer"], expected_signer=profile["signer"],
                preparation=dict(path=str(candidate.result), sha256=digest), guest_ssh=transport["guest_ssh"])
    path = attempt / "transfer-plan.json"
    retry.write_public(path, plan)
    args = ["--plan", path, "--repo-root", ROOT, "--output-dir", attempt / "transfer"]
    if "controller_public_key" in profile:
        args.extend(("--controller-public-key", profile["controller_public_key"]))
    progress("Transferring the complete signed release and source")
    local("taira_release_transfer.py", args, attempt, "transfer")
    # A refusal of the host is still free here. It makes the same checks again before its genesis.
    progress("Checking the received release, the older validators and the prepared seats on the host")
    remote(transport, attempt, "ready", "ready", candidate.commit, digest, candidate.digests, profile["base_port"], commission)
    operation = "cutover-" + secrets.token_hex(16)
    progress(f"Generating signed genesis and installing full_inrou under {host.RUNTIME / operation}")
    request = [candidate.commit, digest, operation, candidate.digests, None, profile["base_port"]]
    if replacement is None:
        admission = dual.packet(commission, candidate.commit, digest)
        # The record below uses up the attempt, so this is the last moment to refuse for free.
        dual.start_founding(admission, dual.HANDOVER_TIME)
        record = "commission-second.json" if "prior_terminal_sha256" in admission else "commission-attempt.json"
        retry.write_public(attempt.parent / record,
                           dual.marker(admission, candidate.commit, operation))
        result = remote(transport, attempt, "first-install", "initialize", *request, None, commission)
        return completed_network(result, candidate.commit)
    # The host can complete after this connection ends. The next run asks for this operation.
    retry.write_public(attempt / "replacement.json", dict(operation=operation, replacement=replacement))
    result = remote(transport, attempt, "replacement", "initialize", *request, replacement)
    return accept_replacement(attempt, operation, replacement, result)


def verify_installed(transport, attempt, network, inputs, candidate, *, commissioning=False):
    """The initial ceremony proves the seats before opening the faucet to users."""
    algorithms = list(founding.SIGNING_ALGORITHMS)
    if not commissioning:
        progress("Verifying ordinary accounts, tokens, paid SCCP registration and contracts on public Taira")
    public = () if commissioning else (algorithms,)
    verified = remote(transport, attempt, "verify", "verify_running", network, *inputs,
                      candidate.commit, candidate.digests, *public)
    identity = {"commit": candidate.commit, "network_id": network, "verified": True}
    need(isinstance(verified, dict) and all(verified.get(k) == v for k, v in identity.items())
         and verified.get("verified") is True, "the running Taira release does not match this deployment")
    if commissioning:
        need(verified == identity, "unexpected activity during commissioning")
        return
    need(verified.get("algorithms") == algorithms, "missing public signing evidence")
    host.validate_public_receipt(verified.get("public_nexus"), network, algorithms)
    progress(f"Verified {len(algorithms)} signing algorithms, token issuance and transfers, "
             f"SCCP registration and contract state. Receipts in {attempt / 'verify.json'}")


def deploy(args):
    """Deploy a compatible update or a fresh, independently signed Taira network."""
    if args.commission_sha256 is not None:
        founding.require_selection()
    state = args.state_dir
    need(state == Path.home() / ".iroha/taira-kusd-deploy", "isolated controller state required")
    progress("Checking signed release and controller sources")
    commit, signer = build.signed_head(ROOT)
    signed_sources(commit)
    need(args.replace_network is None, "no existing network may be replaced")
    replacement = approved_replacement(args, commit)
    profile = approve_settings(args, signer)
    transport = routes(profile)
    anchor = state / "network.json"
    network = constants.canonical_network_id(read(anchor)["network_id"]) if os.path.lexists(anchor) else None
    attempt = state / ("attempt-" + secrets.token_hex(12))
    attempt.mkdir(mode=0o700)
    progress(f"Checking four Taira seats. Private records in {attempt}")
    inputs = (host.api_ports(profile["base_port"]), update.sha(retry.public_record(HERE / "taira_validator_unit.py")))
    need(not list(state.glob("attempt-*/replacement.json")), "no prior replacements in sidecar state")
    commission = None
    marker = state / "commission-attempt.json"
    resume = None
    terminal = state / "commission-not-applied.json"
    second = state / "commission-second.json"
    undone = state / "commission-rolled-back.json"
    need(not (os.path.lexists(terminal) and os.path.lexists(undone)), "conflicting terminal decisions")
    need(not (args.reconcile_commission and args.retire_rollback), "choose one reconciliation")
    if os.path.lexists(undone) or args.retire_rollback:
        terminal = undone
    if args.reconcile_commission or args.retire_rollback:
        need(network is None and os.path.lexists(marker) and not os.path.lexists(terminal)
             and not os.path.lexists(second), "only one unanchored first operation may be reconciled")
    if network is None:
        need(args.commission_sha256 is not None, "unanchored seats require commissioning evidence")
    if args.commission_sha256 is not None:
        need(network is None and not args.preserve_ledger and
             re.fullmatch("[0-9a-f]{64}", args.commission_sha256), "invalid first-install request")
        import taira_kusd_commission as dual
        raw = retry.public_record(state / ("commission-" + args.commission_sha256 + ".json"),
                                  args.commission_sha256, private=True, limit=1024**2)
        commission = dict(raw=raw, digest=args.commission_sha256)
        receipt = retry.decode(raw)
        selection = dual.packet(commission, commit, receipt["observation"]["plan"]["build_receipt_sha256"])
        if os.path.lexists(terminal):
            dual.next_marker(read(marker), read(terminal), selection)
            marker = second
        else:
            need("prior_terminal_sha256" not in selection and not os.path.lexists(second),
                 "missing independent terminal decision")
        if os.path.lexists(marker):
            resume = read(marker)
            need(resume["commit"] == commit, "must recover with the same signed release")
    if args.reconcile_commission:
        dual.renewable(selection, resume, "nonapplication")
        outcome = remote(transport, attempt, "reconcile", "inspect_host", None, *inputs, commit,
                         commission, resume, True)
        expected = dict(schema="tonswap.taira-dual.nonapplication.v1", operation=resume["operation"],
                        marker_sha256=dual.c.canonical_sha256(resume), reason=outcome.get("reason"),
                        review_sha256=dual.c.canonical_sha256(selection), applied=False, deployment_authorized=False)
        need(outcome == expected and outcome["reason"] in dual.NOT_APPLIED,
             "incomplete terminal nonapplication proof")
        retry.write_public(terminal, expected)
        progress("Preserved the original attempt. No installation started. Separate fresh review required.")
        return
    if args.retire_rollback:
        dual.renewable(selection, resume, "rolled-back")
        outcome = remote(transport, attempt, "retire", "retire_rollback", inputs[0], commit, commission, resume)
        expected = dict(schema="tonswap.taira-dual.rolled-back.v1", reason="rolled-back-completely",
                        marker_sha256=dual.c.canonical_sha256(resume), review_sha256=dual.c.canonical_sha256(selection),
                        operation=resume["operation"], native_receipt_sha256=outcome.get("native_receipt_sha256"),
                        applied=True, deployment_authorized=False)
        need(outcome == expected, "incomplete terminal rollback proof")
        dual.c.digest(outcome["native_receipt_sha256"], "native rollback receipt")
        retry.write_public(terminal, expected)
        progress("Seats cleared after the native rollback. Nothing was installed. Separate fresh review required.")
        return
    observed = remote(transport, attempt, "inspection", "inspect_host", network, *inputs, commit, commission, resume)
    need(observed["action"] != "catalog8-occupied",
         "The BPNG catalog8 validators occupy Taira. An owner-authorized transition to "
         "the native reset guards is required before replacing this installation.")
    fresh = observed["action"] == "initialize"
    if fresh:
        need(resume is None, "never replay a prior commission")
        need(commission is not None, "first installation requires a reviewed commission packet")
        need(not args.preserve_ledger, "--preserve-ledger requires an existing Taira installation")
        need(not os.path.lexists(anchor), "this controller already has a Taira ledger. Refusing fresh genesis")
        dual.start_founding(selection, dual.HANDOVER_TIME)
    else:
        record = installation_record(observed, transport, attempt, network)
        if network is None:
            need(commission and resume and observed["action"] == "adopt"
                 and record["current"]["commit"] == commit,
                 "an unanchored installation requires the exact commissioning attempt")
            network = record["network_id"]
            need(network not in (host.guest.ORIGINAL_TAIRA, host.guest.REPLACEABLE_TAIRA),
                 "a prior network cannot be adopted")
    need(replacement is None or not fresh and network == replacement["network_id"]
         and record["current"]["commit"] != commit,
         "the approved replacement needs its named network installed and a different release")
    progress(f"Building all {len(release.BINARIES)} Linux programs for {commit[:12]}")
    candidate = build.build_release(ROOT, state / ("build-" + commit), commit=commit, signer=signer,
                                    zig_sha256=profile["zig_sha256"],
                                    cargo_zigbuild_sha256=profile["cargo_zigbuild_sha256"])
    signed_sources(commit)
    if replacement is not None:
        network = initialize(candidate, profile, transport, attempt, replacement)
        pin_replacement(state, replacement["network_id"], network)
        # Only after the anchor names the new network: a validator outside its AppArmor
        # profile then fails this command and every repeat, but hides nothing.
        verify_installed(transport, attempt, network, inputs, candidate)
        fresh = True
    elif not fresh and record["current"]["commit"] == commit:
        verify_installed(transport, attempt, network, inputs, candidate, commissioning=resume is not None)
        if resume is not None:
            again = remote(transport, attempt, "recovered", "inspect_host", None, *inputs, commit, commission, resume)
            need(again["commissioning"] == observed["commissioning"], "recovery proof changed")
            retry.write_public(anchor, {"network_id": network})
        progress("This exact Taira release is already installed")
    elif not fresh:
        decision = update_existing(record, candidate, attempt, signer=profile["signer"])
        need(decision is None,
             "Incompatible occupied Taira history requires a certified full-State genesis. "
             "Retain all four stores and the existing network anchor.")
        verify_installed(transport, attempt, network, inputs, candidate)
    else:
        network = initialize(candidate, profile, transport, attempt, commission=commission)
        need(network not in (host.guest.ORIGINAL_TAIRA, host.guest.REPLACEABLE_TAIRA), "unexpected incumbent")
        verify_installed(transport, attempt, network, inputs, candidate, commissioning=True)
        again = remote(transport, attempt, "installed", "inspect_host", None, *inputs, commit, commission, read(marker))
        need(again["commissioning"]["network_id"] == network, "new ledger proof changed")
        retry.write_public(anchor, {"network_id": network})
    retry.write_public(attempt / "completed.json", {"commit": commit, "network_id": network, "fresh_genesis": fresh})
    progress(f"Complete. Taira {commit[:12]} on {network}")


def parser():
    result = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    result.add_argument("--state-dir", type=Path, default=Path.home() / ".iroha/taira-kusd-deploy",
                        help="private operator settings, resumable builds and attempts")
    result.add_argument("--identity", type=Path, help="private SSH identity path for the provisioned OVH login")
    result.add_argument("--known-hosts", type=Path, help="public file containing the provisioned OVH Ed25519 key")
    result.add_argument("--controller-public-key", type=Path, help="public .pub file for SSH-signed Git commits")
    result.add_argument("--edge-user", help="approved unprivileged edge service account (taira-kusd-edge)")
    result.add_argument("--base-api-port", type=int,
                        help=f"first of four consecutive Torii loopback ports (OVH default {host.OVH_BASE_PORT})")
    result.add_argument("--preserve-ledger", action="store_true",
                        help="update an existing compatible ledger only and never generate genesis")
    result.add_argument("--replace-network", metavar="NETWORK_ID",
                        help="replace the one network covered by the owner's recorded exception with an empty genesis")
    result.add_argument("--sccp-operator-public-key", metavar="PUBLIC_KEY",
                        help="with --replace-network, the owner-held key that administers the SCCP test routes")
    result.add_argument("--reconcile-commission", action="store_true",
                        help="record the proof that the first attempt never started native apply, and stop")
    result.add_argument("--retire-rollback", action="store_true",
                        help="after a proven complete native rollback, clear the four seats, record it and stop")
    result.add_argument("--commission-sha256", help="independent hash of the approved first-install packet")
    result.add_argument("--plan-only", action="store_true", help="print the local release scope without SSH or builds")
    return result


def main():
    args = parser().parse_args()
    need(args.replace_network is None and args.sccp_operator_public_key is None,
         "no network replacement or operator override")
    need(args.state_dir == Path.home() / ".iroha/taira-kusd-deploy", "dedicated state directory only")
    if args.plan_only:
        replacement = approved_replacement(args, None)
        scope = ("same ledger only" if args.preserve_ledger
                 else "full_inrou on fresh genesis" if replacement is not None
                 else "compatible update or full_inrou on vacant seats")
        print(f"Taira OVH Linux x86_64  •  4 validators  •  {scope}")
        print("Build and install", ", ".join(name for name, _ in release.BINARIES))
        print("Enable package defaults plus", ", ".join(release.TAIRA_RELEASE_FEATURES))
        if not args.preserve_ledger:
            print("If this founds a network, its first block decides:")
            for line in founding.choices():
                print(f"  {line}")
        if args.preserve_ledger:
            print("Stop on vacant seats or incompatible history. Never generate genesis.")
        elif replacement is not None:
            print(f"Replace {args.replace_network} with an empty genesis and archive its four ledgers.")
            print(f"SCCP operator {args.sccp_operator_public_key}. Keep the original BPNG network running.")
            return
        else:
            print("Keep compatible history. Initialize vacant seats only. Stop on incompatible history.")
        if args.commission_sha256 is None:
            print("Verify public signers, issuance, paid SCCP registration and contracts with new test accounts.")
        print("Preserve the full State and original BPNG history. Never resubmit payments.")
        return
    os.umask(0o077)
    with controller_lock(args.state_dir):
        deploy(args)


if __name__ == "__main__":
    try:
        main()
    except subprocess.SubprocessError as error:
        raise SystemExit(f"Taira deployment stopped ({type(error).__name__}). Check the private attempt.") from None
    except (OSError, RuntimeError, ValueError, KeyError, TypeError, EOFError) as error:
        raise SystemExit(f"Taira deployment stopped. {error}") from None
