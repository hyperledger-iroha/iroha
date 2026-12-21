"""Produce a fresh Taira deployment bundle offline on the validator host.

Only the native release generates or consumes signing material. No service is
stopped or started here. The caller selects an authorized fresh installation
before calling this module and retains the run directory for the validators.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import stat
import subprocess
import time

from taira_constants import CHAIN_ID, SLUGS, canonical_network_id


RUNTIME_ROOT = Path("/private/runtime/taira-public-reset")
INROU_CANARY = Path("/private/runtime/taira-inrou-canary")
INROU_ASSETS = Path("/private/runtime/taira-inrou-assets")


def _directory(path: Path) -> None:
    """Match the native producer's owner-only directory requirements."""
    info = path.lstat()
    if (path.resolve(strict=True) != path or not stat.S_ISDIR(info.st_mode)
            or info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700):
        raise ValueError(f"expected a direct owner-only directory at {path}")


def _file(path: Path, mode: int | None = 0o600) -> os.stat_result:
    """Check custody without reading the contents of private files."""
    info = path.lstat()
    if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
            or info.st_nlink != 1 or not info.st_size or path.resolve(strict=True) != path
            or info.st_mode & 0o022 or mode is not None and stat.S_IMODE(info.st_mode) != mode):
        raise ValueError(f"invalid Taira input or output at {path}")
    return info


def _run(output: Path, step: str, *command, pass_fds=(), report=False):
    """Keep native diagnostics private. Never interpolate child output into errors."""
    log = output / f"{step}.log"
    with os.fdopen(os.open(log, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600), "wb") as err:
        try:
            child = subprocess.run(
                [str(arg) for arg in command], cwd=output, umask=0o077, pass_fds=pass_fds,
                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE if report else subprocess.DEVNULL,
                stderr=err, check=True, timeout=1200,
            )
            if report:
                return json.loads(child.stdout)
        except (subprocess.SubprocessError, ValueError, OSError):
            raise RuntimeError(f"Taira {step} failed. Inspect the private log at {log}") from None


def _workspace(output: Path, iroha: Path, path: Path) -> None:
    """Use the operator's guest workspace, or build it once from the pinned host assets."""
    if path == INROU_CANARY and not os.path.lexists(path):
        kernel = INROU_ASSETS / "vmlinux-x86_64"
        rootfs = INROU_ASSETS / "rootfs-x86_64.ext4"
        initrd = INROU_ASSETS / "initrd-x86_64.img"
        for source in (kernel, rootfs, initrd):
            _file(source, None)
        _run(output, "inrou-workspace", iroha, "taira", "inrou-workspace",
             "--kernel", kernel, "--rootfs", rootfs, "--initrd", initrd, "--output-dir", path,
             "--json")
    for directory, expected in (
        (path, {"container_manifest.json", "service_manifest.json", "bundle.tgz", "inrou"}),
        (path / "inrou", {"x86_64"}),
        (path / "inrou/x86_64", {"vmlinux", "rootfs.ext4", "initrd.img"}),
    ):
        _directory(directory)
        if set(os.listdir(directory)) != expected:
            raise ValueError(f"unexpected or incomplete Inrou workspace at {directory}")
        for name in expected - {"inrou", "x86_64"}:
            _file(directory / name)


def _units(output: Path, bin_dir: Path, beacon: Path | None = None) -> list[str]:
    """Use the unit renderer embedded in the signed release for both startup phases."""
    phase = "units-beacon" if beacon else "units-initial"
    directory = output / phase
    _run(output, phase, bin_dir / "iroha", "taira", "public-reset", "prepare-validator-units",
         "--import-root", bin_dir.parent.parent, "--source-manifest", output / "source-manifest.json",
         "--network-dir", output / "network", "--output-dir", directory,
         *(("--beacon-inputs", beacon) if beacon else ()))
    _directory(directory)
    units = [directory / f"iroha3d-{role}.service" for role in SLUGS]
    for unit in units:
        _file(unit, 0o644)
    return [str(path) for path in units]


def _network_id(network: Path) -> str:
    path = network / "genesis.expected_hash"
    if _file(path).st_size != 75:
        raise ValueError("generated NetworkId length differs")
    identity = path.read_bytes().decode("ascii")
    return canonical_network_id(identity.removesuffix("\n"))


def _generate(output: Path, bin_dir: Path) -> str:
    """Found a new NPoS root and atomically publish the seated genesis identity last."""
    network = output / "network"
    kagami = bin_dir / "kagami"
    _run(output, "network", kagami, "sora-network", "generate", "--profile", "nexus",
         "--peers", 4, "--chain-id", CHAIN_ID, "--bind-host", "127.0.0.1",
         "--public-host", "127.0.0.1", "--base-api-port", 8080, "--base-p2p-port", 1337,
         "--out-dir", network)
    _directory(network)
    before = _network_id(network)
    _run(output, "parliament", bin_dir / "iroha", "--config", network / "client.toml",
         "taira", "seat-parliament", "--localnet-dir", network)
    _run(output, "sign-genesis", kagami, "genesis", "sign", network / "genesis.json",
         "--private-key-file", network / "genesis.private_key",
         "--config", network / "peer0.toml", "--out-file", network / "genesis.signed.nrt",
         "--bound-manifest-out", network / "genesis.json",
         "--nexus-context-output", network / "nexus-amx-context.v1.bin",
         "--sccp-reset-history", output / "sccp-reset-history", "--fresh-sccp-reset-nonce",
         "--expected-hash-out", network / "genesis.expected_hash", "--replace-expected-hash", before)
    after = _network_id(network)
    if before == after:
        raise ValueError("Parliament seating did not change the signed genesis identity")
    return after


def _project_validators(output: Path, bin_dir: Path, commit: str, identity: str) -> list[str]:
    """Rebind generated peers through the descriptor-only native config producer."""
    network = output / "network"
    configs = output / "configs"
    configs.mkdir(mode=0o700)
    cli = (bin_dir / "iroha", "taira", "public-reset")
    key = output / "operator.key"
    report = _run(output, "operator-keygen", *cli, "operator-keygen", "--private-key-file", key,
                  report=True)
    _file(key)
    if (report.get("schema") != "iroha.taira.public-reset.operator-key.v1"
            or report.get("path") != str(key) or not report.get("public_key")):
        raise ValueError("unexpected validator operator identity")
    projected = []
    for index, role in enumerate(SLUGS):
        source = network / f"peer{index}.toml"
        target = configs / source.name
        expected = _file(source)
        with os.fdopen(os.open(source, os.O_RDONLY | os.O_NOFOLLOW), "rb") as held:
            fd = held.fileno()
            if not os.path.samestat(expected, os.fstat(fd)):
                raise ValueError("generated validator config changed")
            _run(output, role, *cli, "materialize-validator-config", "--config-fd", fd,
                 "--localnet-dir", network, "--validator", role, "--network-id", identity,
                 "--genesis-file", f"/srv/taira/{role}/releases/{commit}/genesis/genesis.json",
                 "--operator-public-key", report["public_key"],
                 "--torii-bind-address", f"127.0.0.1:{8080 + index}",
                 "--output", target, pass_fds=(fd,))
        _file(target)
        projected.append(str(target))
    return projected


def _stage_inrou(output: Path, iroha: Path, workspace: Path) -> None:
    """Bind the canary's signed stage to the final four validator configs."""
    clients = output / "clients"
    rows = json.loads((clients / "validator-clients.json").read_bytes())
    if (not isinstance(rows, list) or [row["slug"] for row in rows] != list(SLUGS)
            or any(len({row[key] for row in rows}) != 4 for key in ("account_id", "peer_id"))):
        raise ValueError("Inrou requires four distinct generated validator and peer identities")
    placements = []
    for row in rows:
        placements.extend(("--placement-target", f"{row['account_id']},{row['peer_id']}"))
    # Assembly checks this stage against the dedicated canary, not the faucet signer.
    _run(output, "inrou-stage", iroha, "--config", clients / "runtime-client.toml",
         "taira", "inrou-stage", "--mode", "deploy",
         "--container", workspace / "container_manifest.json",
         "--service", workspace / "service_manifest.json", "--bundle-file", workspace / "bundle.tgz",
         "--sorafs-retention-epoch", int(time.time()) + 30 * 24 * 60 * 60,
         *placements, "--stage-dir", output / "inrou-stage",
         "--bind-validator-config-dir", output / "configs", "--json")
    _directory(output / "inrou-stage")
    _file(output / "inrou-stage/receipt.json")


def prepare_genesis(output: Path, bin_dir: Path, commit: str, inrou_dir: Path,
                    source_manifest: Path) -> dict:
    """Create fresh host-local keys, genesis, clients, Inrou stage and initial units.

    The host worker has already authenticated the imported release and published
    the native source manifest in this new run. It retains the parent directory
    after deployment since the installed units refer to generated signer files.
    """
    output, bin_dir, inrou_dir, source_manifest = map(Path, (output, bin_dir, inrou_dir, source_manifest))
    imported = bin_dir.parent.parent
    if (output.parent != RUNTIME_ROOT or imported.parent != RUNTIME_ROOT
            or bin_dir != imported / "artifacts/bin" or not re.fullmatch("[0-9a-f]{40}", commit)
            or not re.fullmatch(f"release-import-{commit}-[0-9a-f]{{64}}", imported.name)
            or source_manifest != output / "source-manifest.json" or output == imported):
        raise ValueError("fresh Taira run and native import must bind the selected release")
    _directory(output)
    _directory(imported)
    _file(source_manifest)
    for executable in ("kagami", "iroha"):
        _file(bin_dir / executable, 0o755)
    if any(os.path.lexists(output / name) for name in (
        "network", "sccp-reset-history", "canary-key", "public-inputs", "clients", "configs",
        "operator.key", "inrou-stage", "units-initial", "beacon-inputs.json", "units-beacon",
    )):
        raise ValueError("fresh Taira genesis requires a new runtime directory")
    iroha = bin_dir / "iroha"
    _workspace(output, iroha, inrou_dir)
    network_id = _generate(output, bin_dir)
    network = output / "network"
    canary = output / "canary-key"
    public = output / "public-inputs"
    clients = output / "clients"
    cli = (iroha, "taira", "public-reset")
    _run(output, "canary-key", bin_dir / "kagami", "keys", "--algorithm", "ed25519", "--out-dir", canary)
    record = _run(output, "public-inputs", *cli, "prepare-public-inputs",
                  "--localnet-dir", network, "--canary-public-key", canary / "public.key",
                  "--output-dir", public, report=True)
    if (record.get("schema") != "iroha.taira.public-reset.public-inputs.v1"
            or record.get("network_id") != network_id
            or record.get("genesis_hash") != network_id[5:69].lower()):
        raise ValueError("native public inputs differ from the seated genesis")
    _run(output, "runtime-clients", *cli, "prepare-runtime-clients", "--localnet-dir", network,
         "--public-inputs-dir", public, "--canary-key-dir", canary, "--output-dir", clients)
    _directory(clients)
    validator_clients = [clients / f"validator-client-{i}.toml" for i in range(1, 5)]
    token = network / "runtime/onboarding.token"
    for path in (*validator_clients, clients / "runtime-client.toml", clients / "faucet-policy.json",
                 clients / "validator-clients.json", token):
        _file(path)
    configs = _project_validators(output, bin_dir, commit, network_id)
    _stage_inrou(output, iroha, inrou_dir)
    return {
        "qualification_scope": "full_inrou", "network": str(network), "network_id": network_id,
        "genesis_hash": record["genesis_hash"], "public_inputs": str(public),
        "canary_key_dir": str(canary), "runtime_client": str(clients / "runtime-client.toml"),
        "validator_clients": [str(path) for path in validator_clients],
        "validator_clients_file": str(clients / "validator-clients.json"),
        "faucet_policy": str(clients / "faucet-policy.json"), "operator_key": str(output / "operator.key"),
        "onboarding_token": str(token), "inrou_stage": str(output / "inrou-stage"),
        "validator_configs": configs, "initial_units": _units(output, bin_dir),
    }


def prepare_beacon(output: Path, bin_dir: Path, intent: Path) -> dict:
    """Derive the nonce-bound global beacon request and final four credential units."""
    output, bin_dir, intent = map(Path, (output, bin_dir, intent))
    _directory(output)
    _file(intent)
    beacon = output / "beacon-inputs.json"
    _run(output, "beacon-inputs", bin_dir / "iroha", "taira", "public-reset", "prepare-beacon-inputs",
         "--intent", intent, "--public-inputs", output / "public-inputs", "--output", beacon)
    _file(beacon)
    return {"beacon_inputs": str(beacon), "beacon_units": _units(output, bin_dir, beacon)}
