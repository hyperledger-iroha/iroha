"""Install a fresh full Taira network on four verified OVH validators.

The imported native CLI owns validation, signing, preflight, deployment and
recovery. Only the native host owner can supply the signed edge capability.
This worker never treats an unhealthy, stopped or unknown ledger as vacant.
"""
from __future__ import annotations

import contextlib
import hashlib
import itertools
import json
import os
from pathlib import Path
import re
import secrets
import stat
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import urlsplit
import urllib.request

import taira_retry as native
import taira_update_guest as guest
from taira_constants import canonical_network_id


RUNTIME = Path("/data/taira-kusd/private/runtime/taira-public-reset")
OWNER = 0
SERVICE = Path("/data/taira-kusd/srv/taira")
STATE = Path("/data/taira-kusd/var/lib/taira")
GUARDS = STATE / ".public-reset-control-v1"
UNITS = Path("/etc/systemd/system")
SYSTEMCTL = "/usr/bin/systemctl"
PROC = Path("/proc")
ROLES = tuple(f"taira-validator-{n}" for n in range(1, 5))
SCOPE = "full_inrou"
# Small programs carry the votes of the draw between the validators, and without them the chain stops at block 2. A step of
# its own has installed them before. They wait for the number of the network in the file `network` of this folder.
VOTES = Path("/usr/local/lib/taira-kusd-votes")
VOTE_KEEPERS = tuple(f"taira-kusd-votes-keep@{n}.service" for n in range(1, 5))
# How long a chain may stand at its first two blocks before the log says why, in seconds.
VOTE_PATIENCE = 180
require = native.require


def _directory(path: Path, *, private: bool = True) -> int:
    info = native.direct(path).lstat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid()
            and not info.st_mode & 0o022 and (not private or stat.S_IMODE(info.st_mode) == 0o700),
            f"unsafe Taira directory {path}")
    return info.st_dev


def _prepare_journal_root() -> Path:
    """Provision only the private root. The native executor owns all journal entries."""
    require(os.geteuid() == OWNER, "native Taira deployment requires the root controller")
    _directory(RUNTIME)
    journal = RUNTIME / "journal-v1"
    try:
        journal.mkdir(mode=0o700)
    except FileExistsError:
        pass
    _directory(journal)
    # Also seal a prior creation interrupted between mkdir and the parent sync.
    native.sync_directory(RUNTIME)
    return journal


def _public(path: Path, *, limit: int = 1024**2) -> dict | list:
    return native.decode(native.public_record(path, limit=limit))


def _retained_route(custody: Path, capability: dict, ports: list[int]) -> None:
    """Prove the main public name serves the original network and stays there.

    The coordinator always publishes the custody include. Only the exact live bytes
    are admitted, so a deployment cannot move the name to its own validators.
    """
    claims = capability["incumbent"]["claims"]
    live = claims["owned_publication"]["publication"]
    route = native.public_record(live["file"]["path"], live["sha256"],
                                 owner=claims["owner_uid"], limit=1024**2)
    upstreams = re.findall(rb"^[ \t]*server[ \t]+([^\s;{}]+)[^;{}\n]*;", route, re.MULTILINE)
    require(sorted(upstreams) == [b"127.0.0.1:%d" % port for port in guest.ORIGINAL_PORTS]
            and not any(re.search(rb"(?<![0-9])%d(?![0-9])" % port, route) for port in ports),
            "the main public name must serve the original network before a deployment")
    require(native.public_record(custody / "taira.conf", limit=1024**2) == route,
            "a deployment must republish the live public route unchanged")


def _custody(custody: Path, ports: list[int], selection=None) -> tuple[dict, list[str]]:
    """Bind each validator guard and filesystem to the independently captured host pair."""
    require(os.geteuid() == OWNER, "native Taira deployment requires the root controller")
    _directory(custody)
    for name, modes in (
        ("id_ed25519", (0o400, 0o600)), ("owner-signing-key", (0o400, 0o600)),
        ("known_hosts", (0o400, 0o600)), ("trusted-public-key.json", (0o400, 0o600)),
        ("native-edge-capability.json", (0o600,)), ("taira.conf", (0o640,)),
    ):
        # No signing or SSH key contents enter this process.
        info = (custody / name).lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_uid == os.geteuid()
                and info.st_nlink == 1 and stat.S_IMODE(info.st_mode) in modes and info.st_size,
            f"unsafe deployment input {name}")
    trusted = hashlib.sha256(native.public_record(custody / "trusted-public-key.json",
                                                  private=True, limit=4096)).hexdigest()
    capability = _public(custody / "native-edge-capability.json", limit=128 * 1024)
    hosts = capability["captured_hosts"]
    guest = hosts["validator_guest"]
    require(capability["schema"] == "iroha.taira.public-reset.native-edge-capability.v1"
            and hosts["provider"] == "ovh" and guest["platform"]["kvm_api_version"] == 12
            and guest["custody_root"] == str(GUARDS), "full Taira requires the provisioned OVH KVM host")
    hashes = []
    for slug in ROLES:
        service, state, guard = SERVICE / slug, STATE / slug, GUARDS / slug
        require(_directory(service, private=False) == _directory(guard) == _directory(state),
                f"{slug} needs state on the guarded filesystem")
        raw = native.public_record(guard / "guard.json", private=True, limit=65536)
        require(native.decode(raw) == {
            "schema": "iroha.taira.public-reset.host-guard.v1", "host_slug": slug,
            "service_root": str(service), "state_root": str(state),
            "trusted_key_sha256": trusted, "dispatcher_path": guest["dispatcher_path"],
            "dispatcher_sha256": guest["dispatcher_sha256"],
            "upload_parent": str(service / ".public-reset-upload-v1"),
        }, f"{slug} guard does not match the provisioned Taira authority")
        hashes.append(hashlib.sha256(raw).hexdigest())
    require(hashes[0] == guest["guard_sha256"], "Taira coordinator guard differs from the host pair")
    if selection is None:
        _retained_route(custody, capability, ports)
    else:
        from taira_kusd_commission import verify_route
        verify_route(custody, capability, ports, selection)
    return capability, hashes


def check_vacant(custody: Path, ports: list[int], selection=None) -> tuple[dict, list[str]]:
    """Require existing owner custody, four empty state roots and no selected release."""
    binding = _custody(custody, ports, selection)
    for slug in ROLES:
        require(not any((STATE / slug).iterdir()), f"{slug} has existing state")
        for entry in (SERVICE / slug).iterdir():
            if entry.name == "releases":
                _directory(entry, private=False)
                require(not any(entry.iterdir()), f"{slug} has a prior release")
            elif entry.name == ".public-reset-upload-v1":
                _directory(entry)
            else:
                raise RuntimeError(f"{slug} has an active selector or unrecognized service files")
    return binding


def _updated_release(deployment: dict) -> dict:
    """Require the exact completed routine update, including the installed unit digests."""
    current = deployment["current"]
    attempt, commit = current["attempt_name"], current["commit"]
    version = deployment["schema"].rsplit(".", 1)[-1]
    require((current.get("kind") == "completed-update" if version == "v2" else "kind" not in current)
            and re.fullmatch("update-[0-9a-f]{32}", attempt)
            and current["daemon"] == str(RUNTIME / f"release-{commit}-{attempt}/bin/iroha3d_taira"),
            "unknown routine Taira release")
    root = RUNTIME / attempt
    _directory(root)
    plan = native.decode(native.public_record(root / "intent.json", current["local_plan_sha256"], private=True))
    done = native.decode(native.public_record(root / "result.json", private=True))
    guest.validate_update_plan_shape(plan)
    require(plan["schema"] == current["plan_schema"] == f"taira.daemon-update.plan.{version}"
            and done["schema"] == current["result_schema"] == f"taira.daemon-update.result.{version}"
            and plan["operation"] == attempt and plan["commit"] == done["commit"] == commit
            and plan["network_id"] == done["network_id"] == deployment["network_id"]
            and done["runtime_update_complete"] is True and done["state_preserved"] is True
            and all(plan["deployment"].get(key) == deployment.get(key) for key in (
                "schema", "config_release", "config_filename", "roles", "network_id",
                "kura_hash_journal", "ports", "replay_floor", "config_root", "state_root",
                "runtime_root", "provider", "public_origin"))
            and [row["role"] for row in plan["units"]] == list(ROLES),
            "installed daemon lacks its exact completed update")
    guest.artifact_identity(plan["artifacts"])
    return plan


def _occupied_artifact(role: str, path: Path, source: str, mode: int, limit: int) -> dict:
    """Hash the installed role in place. Private configuration stays in the native reader."""
    before = native.direct(path).lstat()
    require(stat.S_ISREG(before.st_mode) and before.st_uid == OWNER and before.st_nlink == 1
            and 0 < before.st_size <= limit and stat.S_IMODE(before.st_mode) == mode,
            f"unsafe installed {role}")
    digest = guest.native_digest(path)
    require(native.identity(before) == native.identity(path.lstat()), f"installed {role} changed")
    return dict(role=role, path=str(path), sha256=digest, size=before.st_size, mode=mode,
                source_commit=source)


def _running_release(i: int, deployment: dict, plan: dict | None, previous_hash: str) -> dict:
    """Capture the selected configuration and the independently selected running daemon."""
    slug, current = ROLES[i], deployment["current"]
    config_commit, name = deployment["config_release"], deployment.get("config_filename", "config.toml")
    service = SERVICE / slug
    selected = service / "releases" / config_commit
    selector = service / "current"
    _directory(selected, private=False)
    link = selector.lstat()
    require(stat.S_ISLNK(link.st_mode) and link.st_uid == OWNER and os.readlink(selector) == str(selected),
            f"{slug} configuration selector differs")
    ledger = STATE / slug
    _directory(ledger, private=False)
    original = ledger.lstat()
    journal_path = deployment.get("kura_hash_journal", "storage/kura/blocks/canonical/blocks.hashes")
    journal = native.direct(ledger / journal_path).lstat()
    require(stat.S_ISREG(journal.st_mode) and journal.st_uid == OWNER and journal.st_size > 0,
            f"{slug} has no retained ledger")
    unit = UNITS / (slug.replace("taira-validator-", "taira-kusd-validator-", 1) + ".service")
    state = guest.systemd(unit.name)
    require(state["ActiveState"] == "active" and state["SubState"] == "running"
            and state["ControlPID"] == "0" and int(state["MainPID"]) > 0,
            f"{slug} is not the running predecessor")
    if plan is None:
        daemon = selected / "bin/iroha3d_taira"
        command = str(selector / "bin/iroha3d_taira")
        expected = current["daemons"][slug]
        require(expected["resolved"] == str(daemon) and expected["command"] == command,
                f"{slug} observed daemon differs")
    else:
        command = current["daemon"]
        daemon = Path(command)
        expected = plan["artifacts"][0]
    config = selected / "config" / name
    genesis = selected / "genesis"
    mib = 1024 ** 2
    artifacts = [
        _occupied_artifact("iroha3d", daemon, current["commit"], 0o755, 512 * mib),
        _occupied_artifact("config", config, config_commit, 0o600, mib),
        _occupied_artifact("genesis", genesis / "genesis.json", config_commit, 0o644, 64 * mib),
        _occupied_artifact("genesis_hash", genesis / "genesis.sha256", config_commit, 0o644, 65),
        _occupied_artifact("validator_unit", unit, current["commit"], 0o644, mib),
    ]
    require(all(artifacts[0][key] == expected[key] for key in ("size", "sha256"))
            and (plan is None or plan["units"][i]["after_sha256"] == artifacts[-1]["sha256"])
            and artifacts[3]["sha256"] == hashlib.sha256((previous_hash + "\n").encode()).hexdigest(),
            f"{slug} installed release differs from the predecessor")
    argv = [command, "--config", str(selector / "config" / name), "--sora"]
    process = PROC / str(int(state["MainPID"]))
    actual = (process / "cmdline").read_bytes().removesuffix(b"\0").decode().split("\0")
    require(guest.unit_command(native.public_record(unit, artifacts[-1]["sha256"])) == argv
            and actual in (argv, [*argv, "--sumeragi-assert-fresh-key"])
            and os.readlink(process / "exe") == str(daemon), f"{slug} running command differs")
    guest.public_identity(i, expected_commit=current["commit"], minimum_height=deployment["replay_floor"])
    after = ledger.lstat()
    require(guest.systemd(unit.name) == state and native.identity(link) == native.identity(selector.lstat())
            and (after.st_dev, after.st_ino) == (original.st_dev, original.st_ino),
            f"{slug} changed during observation")
    # A rollback restores this directory and no other.
    return dict(commit=config_commit, release_root=str(selected), argv=actual, artifacts=artifacts,
                service_state=dict(state="running", value=dict(device=original.st_dev, inode=original.st_ino)))


def check_occupied(custody: Path, deployment: dict) -> tuple[dict, list[str], list[dict]]:
    """Admit only a complete, live, positively identified Taira predecessor."""
    capability, guards = _custody(custody, deployment["ports"])
    previous = capability["incumbent"]["claims"]["next_genesis_hash"]
    current, ports = deployment["current"], deployment["ports"]
    modern = deployment["schema"] == "taira.runtime-deployment.v2"
    require((modern or deployment["schema"] == "taira.runtime-deployment.v1")
            and deployment["provider"] == "ovh"
            and deployment["public_origin"] == guest.public_origin(deployment["network_id"])
            and deployment["runtime_root"] == str(RUNTIME) and deployment["config_root"] == str(SERVICE)
            and deployment["state_root"] == str(STATE) and deployment["roles"] == list(ROLES)
            and canonical_network_id(deployment["network_id"])[5:69].lower() == previous
            and re.fullmatch("[0-9a-f]{40}", deployment["config_release"])
            and re.fullmatch("[0-9a-f]{40}", current["commit"])
            and ("config_filename" in deployment) == ("kura_hash_journal" in deployment) == modern
            and (not modern or (deployment["config_filename"] in ("config.toml", "beacon.toml")
                 and deployment["kura_hash_journal"] in ("storage/blocks/canonical/blocks.hashes",
                                                         "storage/kura/blocks/canonical/blocks.hashes")))
            and len(ports) == len(set(ports)) == len(ROLES)
            and all(type(p) is int and 0 < p <= 65535 for p in ports)
            and type(deployment["replay_floor"]) is int and deployment["replay_floor"] > 0,
            "deployment does not identify the captured Taira network")
    if modern and current["kind"] == "observed-installation":
        require(current["commit"] == deployment["config_release"] and set(current["daemons"]) == set(ROLES),
                "observed installation differs from the selected release")
        plan = None
    else:
        plan = _updated_release(deployment)
    guest.ROLES, guest.PORTS, guest.NETWORK = ROLES, tuple(ports), deployment["network_id"]
    releases = [_running_release(i, deployment, plan, previous) for i in range(len(ROLES))]
    require(len({r["artifacts"][2]["sha256"] for r in releases}) == 1, "installed genesis bytes differ")
    return capability, guards, releases


# One physical OVH host, including all artifact uploads, preseed and recovery budgets, must fit
# the native twelve-hour maximum execution lease. `convergence` waits for four new validators and
# `canary` covers all eight signed steps, four restarts and the wait for them. A restarted
# validator executes the genesis again, and running out of time there rolls the whole founding
# back. So these two get the room, and an upload or one restart command does not.
TIMEOUTS = dict(stop_secs=60, install_secs=170, reset_secs=120, preseed_secs=1800,
                start_secs=300, convergence_secs=500, canary_secs=500, restart_secs=150,
                edge_secs=120, cleanup_secs=120, rollback_secs=240)


def _topology(bin_dir: Path, commit: str, genesis: dict, source_manifest: Path,
              custody: Path, capability: dict, guards: list[str], releases: list[dict] | None) -> dict:
    """Project only owner-selected inputs. The native CLI derives every candidate pin."""
    public_dir = Path(genesis["public_inputs"])
    public = _public(public_dir / "public-inputs.json")
    hosts = capability["captured_hosts"]
    guest, edge = hosts["validator_guest"], hosts["native_edge"]
    prior = capability["incumbent"]["claims"]
    require(public["genesis_hash"] == genesis["genesis_hash"] != prior["next_genesis_hash"]
            and public["network_id"] == genesis["network_id"],
            "the fresh public genesis must match the generated network and differ from the incumbent")
    require(len(genesis["initial_units"]) == len(genesis["validator_configs"]) == len(ROLES)
            and genesis["qualification_scope"] == SCOPE, "four full_inrou validators are required")

    def artifact(role, local, remote):
        return dict(role=role, local_path=str(local), remote_path=str(remote))

    validators = []
    for i, slug in enumerate(ROLES):
        service = SERVICE / slug
        release = service / "releases" / commit
        unit = (slug.replace("taira-validator-", "taira-kusd-validator-", 1) + ".service")
        binaries = [artifact(role, bin_dir / name, release / "bin" / name)
                    for role, name in native.BINARY_ROLES.items()]
        validators.append(dict(
            slug=slug, platform=guest["platform"], service_root=str(service),
            state_root=str(STATE / slug), reset_guard=str(GUARDS / slug), systemd_unit=unit,
            endpoint=dict(guest["endpoint"], upload_guard_sha256=guards[i],
                          remote_cli=str(release / "bin/iroha")),
            initial_state=({"state": "vacant", "value": None} if releases is None else
                           {"state": "admitted_release", "value": releases[i]}),
            artifacts=[*binaries,
                       artifact("config", genesis["validator_configs"][i], release / "config/config.toml"),
                       artifact("genesis", public_dir / "genesis.signed.nrt", release / "genesis/genesis.json"),
                       artifact("genesis_hash", public_dir / "genesis.hash", release / "genesis/genesis.sha256"),
                       artifact("validator_unit", genesis["initial_units"][i], release / "systemd" / unit)],
        ))
    service = Path(edge["owner_home"]) / ".local/share/iroha/taira/edge"
    release = service / "releases" / commit
    nonce = secrets.token_hex(16)
    return dict(
        schema="iroha.taira.public-reset.topology-intent.v1", qualification_scope=SCOPE,
        deployment_id=f"taira-public-{commit[:8]}-{nonce}", authorization_nonce=nonce,
        previous_genesis_hash=prior["next_genesis_hash"],
        revision=dict(source_root=str(bin_dir.parents[1] / "source/source"),
                      source_manifest_path=str(source_manifest)),
        hosts=hosts, validators=validators,
        validator_clients=_public(Path(genesis["validator_clients_file"])),
        edge=dict(slug="taira-edge", service_root=str(service), state_root=str(service / "state"),
                  reset_guard=str(Path(edge["custody_root"]) / "taira-edge"), platform=edge["platform"],
                  endpoint=dict(edge["endpoint"], remote_cli=str(release / "bin/iroha"),
                                upload_guard_sha256=edge["guard_sha256"]),
                  nginx_config=prior["owned_publication"]["publication"]["file"]["path"],
                  initial_state={"state": "admitted_release", "value": prior["release"]},
                  artifacts=[artifact("iroha_cli", bin_dir / "iroha", release / "bin/iroha"),
                             artifact("edge_config", custody / "taira.conf", release / "taira.conf")]),
        canary_onboarding_request=public["canary_onboarding_request"],
        canary_public_key=public["canary_public_key"], faucet_policy=_public(Path(genesis["faucet_policy"])),
        fee_intent=dict(payer="authority", sponsor_program=None, sponsor_program_revision=None),
        cleanup=dict(policy="marker_bound_generated_waste_v1", max_reclaim_bytes_per_host=16 * 1024**3,
                     minimum_age_secs=86400, retain_successful_releases=2,
                     delete_only_marker_bound_generated_paths=True, preserve_state=True,
                     preserve_secrets=True, preserve_rollback_release=True),
        timeouts=dict(TIMEOUTS),
    )


def _inactive(path: Path, *, missing: bool) -> None:
    """A failed systemd probe, unknown state or active job never proves absence."""
    expected = dict(ActiveState="inactive", SubState="dead", MainPID="0", ControlPID="0",
                    Job="", ControlGroup="", DropInPaths="")
    result = subprocess.run([SYSTEMCTL, "show", "--all",
                             "--property=" + ",".join([*expected, "LoadState", "FragmentPath"]),
                             path.name], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, check=False, text=True, timeout=30)
    rows = [line.split("=", 1) for line in result.stdout.splitlines()]
    require(result.returncode in ((0, 4) if missing else (0,))
            and len(rows) == len(expected) + 2 and all(len(row) == 2 for row in rows),
            f"cannot attest inactive unit {path.name}")
    state = dict(rows)
    absent = dict(expected, LoadState="not-found", FragmentPath="")
    loaded = dict(expected, LoadState="loaded", FragmentPath=str(path))
    require(state == absent or (not missing and state == loaded),
            f"{path.name} is active, pending or owned by another configuration")


def _reload() -> None:
    subprocess.run([SYSTEMCTL, "daemon-reload"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, check=True, timeout=60)


def _provision_units(inventory: dict, created: dict) -> None:
    """Publish only absent initial fragments. Activation belongs to public-reset apply."""
    _directory(UNITS, private=False)
    pending = {}
    for slug, row in zip(ROLES, inventory["validators"], strict=True):
        path = UNITS / (slug.replace("taira-validator-", "taira-kusd-validator-", 1) + ".service")
        unit = row["artifacts"][-1]
        require(row["systemd_unit"] == path.name and unit["role"] == "validator_unit"
                and unit["sha256"] == row["systemd_unit_sha256"], "signed unit identity differs")
        data = native.public_record(unit["local_path"], unit["sha256"], limit=1024**2)
        try:
            info = path.lstat()
        except FileNotFoundError:
            _inactive(path, missing=True)
            pending[path] = data
        else:
            _inactive(path, missing=False)
            require(stat.S_IMODE(info.st_mode) == 0o644
                    and native.public_record(path, limit=1024**2) == data,
                    f"refusing to replace existing unit {path.name}")
    for path, data in pending.items():
        with tempfile.NamedTemporaryFile(dir=UNITS, prefix=".taira-") as staging:
            staging.write(data)
            staging.flush()
            os.fchmod(staging.fileno(), 0o644)
            os.fsync(staging.fileno())
            info = os.fstat(staging.fileno())
            os.link(staging.name, path, follow_symlinks=False)
            created[path] = (info, data)
    if created:
        native.sync_directory(UNITS)
        _reload()


def _undo_units(created: dict) -> None:
    """On preflight failure remove only our unchanged, still inactive publications."""
    retained = []
    removed = False
    for path, (info, data) in created.items():
        try:
            _inactive(path, missing=False)
            current = path.lstat()
            require(os.path.samestat(current, info) and current.st_mode == info.st_mode
                    and native.public_record(path, limit=1024**2) == data, "unit changed")
            path.unlink()
            removed = True
        except (OSError, RuntimeError, subprocess.SubprocessError):
            retained.append(path.name)
    if removed:
        native.sync_directory(UNITS)
        _reload()
    require(not retained, "preflight failed, could not safely remove " + ", ".join(retained))


def retire_rolled_back(inventory: dict, journal: dict, output: Path) -> None:
    """Clear the four seats after a proven native rollback. Repeatable after an interruption.

    Native rollback leaves its uploads and the four inactive initial units. The uploads move into
    the attempt folder. A unit goes only while it equals the original retained in that folder.
    The validated native `journal` names the seats with an upload.
    """
    nonce = inventory["authorization_nonce"]
    require(re.fullmatch("[0-9a-f]{32}", nonce) and output.parent == RUNTIME, "wrong retired attempt")
    archive = output / "retired-uploads"
    archive.mkdir(mode=0o700, exist_ok=True)
    device = _directory(archive)
    moves, units = [], {}
    touched = journal["touched_validators"]
    # A seat is named before its first upload, so the last one of a failed `stage` can be without one.
    unsure = touched[-1:] if journal["next_step"] == native.qualification_steps(SCOPE).index("stage") else []
    for slug, row in zip(ROLES, inventory["validators"], strict=True):
        namespace, target = SERVICE / slug / ".public-reset-upload-v1", archive / slug
        require(_directory(namespace) == device, "uploads are on another filesystem")
        found = [entry.name for entry in namespace.iterdir()]
        retired = os.path.lexists(target)
        require((slug in touched or not retired) and (
                found == ([nonce] if slug in touched and not retired else []) or slug in unsure and not found),
                f"{slug} has an upload of another attempt")
        if found:
            _directory(namespace / nonce)
            moves.append((namespace, target))
        path = UNITS / (slug.replace("taira-validator-", "taira-kusd-validator-", 1) + ".service")
        unit = row["artifacts"][-1]
        require(row["slug"] == slug and row["systemd_unit"] == path.name and unit["role"] == "validator_unit"
                and unit["sha256"] == row["systemd_unit_sha256"], "signed unit identity differs")
        original = Path(unit["local_path"])
        require(original.is_relative_to(output), "unit original is not retained with the attempt")
        data = native.public_record(original, unit["sha256"], limit=1024**2)
        if os.path.lexists(path):
            _inactive(path, missing=False)
            require(native.public_record(path, limit=1024**2) == data, f"{path.name} changed after the rollback")
            units[path] = (path.lstat(), data)
    # Every seat was checked before the first change.
    for namespace, target in moves:
        os.rename(namespace / nonce, target)
        native.sync_directory(archive)
        native.sync_directory(namespace)
    _undo_units(units)
    if not units:
        _reload()


def _inputs(genesis: dict, custody: Path) -> tuple[list, list, list]:
    paths = [
        "--public-inputs", genesis["public_inputs"],
        "--runtime-client-config", genesis["runtime_client"],
        "--validator-client-config", *genesis["validator_clients"],
        "--validator-operator-key", genesis["operator_key"],
        "--onboarding-token", genesis["onboarding_token"],
        "--inrou-stage-dir", genesis["inrou_stage"],
        "--validator-unit", *genesis["initial_units"],
        "--native-edge-capability", str(custody / "native-edge-capability.json"),
        "--known-hosts", str(custody / "known_hosts"),
    ]
    static, grouped = native.local_arguments(json.dumps(paths), SCOPE)
    derived = [*static, *(item for row in genesis["seats"] for item in ("--pq-seat", row["source_path"]))]
    return static, derived, native.apply_arguments(grouped, SCOPE)


def _authentication(inventory: Path, authorization: Path, custody: Path) -> list:
    return ["--inventory", inventory, "--authorization", authorization,
            "--trusted-public-key", custody / "trusted-public-key.json", "--ssh-identity", custody / "id_ed25519",
            "--known-hosts", custody / "known_hosts"]


def check_vote_carriers() -> None:
    """All four keepers run. They are the last thing that their own step starts."""
    answer = guest.command([SYSTEMCTL, "show", "--property=ActiveState", "--value", *VOTE_KEEPERS])
    require(answer.split() == [b"active"] * len(VOTE_KEEPERS),
            "the programs that carry the votes between the validators are not all there. Install them first")
    info = native.direct(VOTES).lstat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == os.geteuid() and stat.S_IMODE(info.st_mode) == 0o755,
            f"unsafe folder of the vote carriers: {VOTES}")


def tell_vote_carriers(network_id: str) -> None:
    """Give them the number of the signed network. It replaces that of an earlier attempt, and a rollback leaves it."""
    number = canonical_network_id(network_id)[5:69].lower()
    check_vote_carriers()
    new = VOTES / ".network.new"
    new.unlink(missing_ok=True)
    native.write_public_bytes(new, f"TAIRA_NETWORK={number}\n".encode(), mode=0o644)
    os.replace(new, VOTES / "network")
    native.sync_directory(VOTES)


def _blocks(port: int) -> int | None:
    request = urllib.request.Request(f"http://127.0.0.1:{port}/status", headers={"Accept": "application/json"})
    try:
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(request, timeout=5) as answer:
            return int(json.loads(answer.read(4_000_000))["blocks"])
    except (OSError, ValueError, KeyError, TypeError):
        return None   # It does not run yet, or not any more.


@contextlib.contextmanager
def watch_votes(ports: list[int]):
    """Say it in plain words if the chain does not get beyond block 2 after its start. This changes nothing."""
    ended = threading.Event()

    def watch():
        since = None
        while not ended.wait(10):
            heights = [height for height in map(_blocks, ports) if height is not None]
            if heights and max(heights) > 2:
                return
            since = (since or time.monotonic()) if heights else None
            if since is not None and time.monotonic() - since >= VOTE_PATIENCE:
                print(f"[Taira] The chain still stands at block {max(heights)}. Without work that is right. If work is "
                      "waiting, the votes do not arrive: look at the carriers (vote_carriers.py --look)",
                      file=sys.stderr, flush=True)
                return
    thread = threading.Thread(target=watch, daemon=True)
    thread.start()
    try:
        yield
    finally:
        ended.set()
        thread.join()


def check_programs(bins: Path) -> None:
    """Ask the programs whether they know every command of the founding with all its options.

    The first unknown one would stop the founding when the attempt is already recorded, perhaps after the hours of the
    one-time keys.

    With `--help` at the end a program reads the options in front of it and then does nothing. The values only have the
    right form, and nothing looks for the files.
    """
    from taira_deploy_genesis import clock_account, native_commands
    none = Path("/none")
    paths = {name: str(none) for name in ("public_inputs", "runtime_client", "operator_key", "onboarding_token", "inrou_stage")}
    genesis = dict(paths, validator_clients=[str(none)] * 4, initial_units=[str(none)] * 4,
                   seats=[{"source_path": str(none)}] * 4)
    _, local, runtime = _inputs(genesis, none)
    authentication = _authentication(none, none, none)
    cli = [bins / "iroha", "taira", "public-reset"]
    for command in (
            *native_commands(bins, guest.REPLACEABLE_TAIRA),
            [*cli, "assemble", "--intent", none, *local, "--output", none],
            [*cli, "authorize", "--inventory", none, *local, "--trusted-public-key", none, "--signing-key-fd", 3,
             "--output", none],
            [*cli, "preflight", *authentication], [*cli, "apply", *authentication, *runtime]):
        words = [*map(str, command), "--help"]
        # The name of a command stands in front of its options and its first value.
        start = {"--config": 3, "--machine": 2}.get(words[1], 1)
        name = " ".join([Path(words[0]).name,
                         *itertools.takewhile(re.compile("[a-z][a-z-]*").fullmatch, words[start:])])
        # An empty environment, because the commands read nothing from it here.
        code = subprocess.run(words, env={"PATH": "/usr/bin:/bin"}, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                              stderr=subprocess.DEVNULL, timeout=60).returncode
        require(code == 0, f"this release does not know `{name}` with the options of the founding")
    clock_account(bins / "iroha")


def _check_inventory(value: dict, intent: dict, commit: str, genesis_hash: str, seats: list) -> None:
    """Check the actual native assembly before opening any release-owner signing descriptor."""
    native.require_candidate_probe_inventory(value)
    require(value["revision"]["commit"] == commit and value["next_genesis_hash"] == genesis_hash
            and all(value[key] == intent[key] for key in (
                "authorization_nonce", "deployment_id", "previous_genesis_hash", "qualification_scope",
                "validator_clients", "hosts")) and value["edge"]["initial_state"] == intent["edge"]["initial_state"],
            "native assembly differs from the proposed full Taira network")
    # There is no other draw than the one with the keys of the seats.
    require(value["beacon_bootstrap"] is None and value["pq_bootstrap"]["seats"] == seats,
            "native assembly has other keys of the validators than the founding")
    for row, expected in zip(value["validators"], intent["validators"], strict=True):
        require(row["initial_state"] == expected["initial_state"]
                and row["slug"] == expected["slug"]
                and [{key: entry[key] for key in ("role", "local_path", "remote_path")}
                     for entry in row["artifacts"]] == expected["artifacts"],
                "native assembly changed validator bindings")


def deploy_reset(output: Path, bin_dir: Path, commit: str, genesis: dict, source_manifest: Path,
                 custody: Path, *, apply: bool, deployment: dict | None = None,
                 selection=None, prior=None, commission=None) -> dict:
    """Preview a checked inventory. Fresh genesis needs vacant seats or the owner's one exception."""
    import taira_kusd_commission as dual
    require(deployment is None and selection and commission and prior, "new isolated vacant seats only")
    build = selection["observation"]["plan"]["build_receipt_sha256"]
    require(selection == dual.packet(commission, commit, build), "wrong commissioning request")

    require(deployment is None or not apply or deployment["network_id"] == guest.REPLACEABLE_TAIRA,
            "occupied Taira seats require a certified full-State transition and permit preview only")
    _directory(output)
    require(output.parent == RUNTIME and re.fullmatch("[0-9a-f]{40}", commit)
            and bin_dir.parents[2] == RUNTIME
            and re.fullmatch(f"release-import-{commit}-[0-9a-f]{{64}}", bin_dir.parents[1].name)
            and bin_dir.parts[-2:] == ("artifacts", "bin"), "wrong Taira run or signed import")
    if deployment is None:
        ports = [urlsplit(row["probe_origin"]).port for row in _public(Path(genesis["validator_clients_file"]))]
        capability, guards = check_vacant(custody, ports, selection)
        releases = None
    else:
        capability, guards, releases = check_occupied(custody, deployment)
        require(commit != deployment["config_release"] and commit != deployment["current"]["commit"]
                and all(not os.path.lexists(SERVICE / role / "releases" / commit) for role in ROLES),
                "candidate requires a distinct unoccupied Taira release")
    intent = _topology(bin_dir, commit, genesis, source_manifest, custody, capability, guards, releases)
    assembly, logs = output / "assembly", output / "native"
    assembly.mkdir(mode=0o700)
    logs.mkdir(mode=0o700)
    draft, inventory, authorization = (assembly / name for name in
                                       ("topology-intent.json", "inventory.json", "authorization.json"))
    native.write_public(draft, intent)
    static, local, runtime = _inputs(genesis, custody)
    native.write_public(assembly / "native-local-args.json", static)
    native.write_public(assembly / "native-assembly-args.json", local)
    cli = [bin_dir / "iroha", "taira", "public-reset"]
    native.run_native([*cli, "assemble", "--intent", draft, *local, "--output", inventory],
                      logs / "assemble", phase="assemble")
    raw = native.public_record(inventory, private=True)
    assembled = native.decode(raw)
    _check_inventory(assembled, intent, commit, genesis["genesis_hash"], genesis["seats"])
    result = dict(commit=commit, deployment_id=intent["deployment_id"], qualification_scope=SCOPE,
                  network_id=genesis["network_id"], genesis_hash=genesis["genesis_hash"],
                  inventory=str(inventory), completed=False)
    if deployment is not None:
        result["previous_network_id"] = deployment["network_id"]
    if not apply:
        return result

    sizing = dual.staged(selection, assembled, genesis['inrou_stage'], bin_dir, commit)
    native.write_public(assembly / "capacity.json", sizing)
    dual.recheck(commission, commit, build, prior)
    require(check_vacant(custody, ports, selection) == (capability, guards), "custody changed before authorization")
    # Genesis is signed, and no validator runs yet.
    tell_vote_carriers(genesis["network_id"])
    journal = _prepare_journal_root()
    trusted = custody / "trusted-public-key.json"
    dual.start_only(selection)
    native.write_public(output / "authorization-started.json", {"inventory": hashlib.sha256(raw).hexdigest()})
    native.authorize_native(cli, assembly, local, {"signing_key": custody / "owner-signing-key",
                                                  "trusted_public_key": trusted}, logs / "authorize")
    # The time in the signature itself. The program checks the whole release again before it signs, and counts from here.
    signed_at = json.loads(native.public_record(authorization, private=True))["claims"]["issued_at_unix_ms"] / 1000
    authentication = _authentication(inventory, authorization, custody)
    if deployment is None:
        dual.recheck(commission, commit, build, prior)
        require(check_vacant(custody, ports, selection) == (capability, guards), "Taira first-install custody changed")
    else:
        require(check_occupied(custody, deployment) == (capability, guards, releases),
                "Taira predecessor or custody changed")
    native.public_record(inventory, hashlib.sha256(raw).hexdigest(), private=True)
    template = bin_dir.parents[1] / 'source/source/configs/soranexus/taira/inrou-ovh.apparmor.in'
    guest.install_inrou_profile(native.public_record(template, limit=16384), commit)
    created = {}
    # Read before the attempt counts as started, because nothing may stop it between that and the native apply.
    watched = [urlsplit(row["probe_origin"]).port for row in _public(Path(genesis["validator_clients_file"]))]
    try:
        # On occupied seats only the native coordinator may archive state, stop
        # services, swap units or restore the signed predecessor.
        if deployment is None:
            _provision_units(assembled, created)
        native.run_native([*cli, "preflight", *authentication], logs / "preflight", phase="preflight")
        frontier = native.preflight_identity(output, assembled)
        require(frontier["inventory_sha256"] == hashlib.sha256(raw).hexdigest(),
                "native preflight did not check the assembled deployment")
        check_vote_carriers()
        require(0 <= time.time() - signed_at <= dual.APPLY_WITHIN,
                "the signature is too old to start apply. Nothing was applied")
        native.write_public(output / "apply-started.json", frontier)
    except BaseException:
        _undo_units(created)
        raise
    # From this point the durable native journal exclusively owns recovery.
    with watch_votes(watched):
        native.run_native([*cli, "apply", *authentication, *runtime], logs / "apply", phase="apply",
                          journal_path=journal / (intent["deployment_id"] + ".journal.json"))
    proof = native.completed_attempt({"runtime_root": str(RUNTIME)}, output, required=True)
    # Commissioning is complete and stays up: a validator outside its profile only fails
    # this command and later checks of the installed release. After a replacement the
    # controller makes the same check once its anchor names the new network, because a
    # failure here would leave the anchor on a network that no longer runs.
    if deployment is None:
        for role in ROLES:
            guest.require_inrou_label(role, int(guest.systemd((role.replace("taira-validator-", "taira-kusd-validator-", 1) + ".service"))["MainPID"]), commit)
    return dict(result, completed=True, receipt=proof["path"], receipt_sha256=proof["sha256"])
