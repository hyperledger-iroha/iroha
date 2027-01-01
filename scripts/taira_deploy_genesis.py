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

from taira_constants import CHAIN_ID, RESET_ORIGIN, SLUGS, canonical_network_id


RUNTIME_ROOT = Path("/private/runtime/taira-public-reset")
INROU_CANARY = Path("/private/runtime/taira-inrou-canary")
INROU_ASSETS = Path("/private/runtime/taira-inrou-assets")
DEFAULT_ORIGINS = tuple(f"https://{role}.sora.org/" for role in SLUGS)
ALTERNATE_P2P_PORT = 21337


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


def _generate(output: Path, bin_dir: Path, base_port: int, p2p_port: int,
              sccp_operator: str | None = None, fhe_governor: str | None = None) -> str:
    """Found a new NPoS root and atomically publish the seated genesis identity last."""
    network = output / "network"
    kagami = bin_dir / "kagami"
    _run(output, "network", kagami, "sora-network", "generate", "--profile", "nexus",
         "--peers", 4, "--chain-id", CHAIN_ID, "--bind-host", "127.0.0.1",
         "--public-host", "127.0.0.1", "--base-api-port", base_port, "--base-p2p-port", p2p_port,
         "--out-dir", network)
    _directory(network)
    before = _network_id(network)
    _run(output, "parliament", bin_dir / "iroha", "--config", network / "client.toml",
         "taira", "seat-parliament", "--localnet-dir", network,
         *(() if sccp_operator is None else ("--sccp-operator-public-key", sccp_operator)),
         *(() if fhe_governor is None else ("--fhe-governor-public-key", fhe_governor)))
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


def _project_config(output: Path, iroha: Path, step: str, command: str,
                    source: Path, target: Path, *options) -> None:
    """Only the native CLI reads the private config through this pinned descriptor."""
    expected = _file(source)
    with os.fdopen(os.open(source, os.O_RDONLY | os.O_NOFOLLOW), "rb") as held:
        fd = held.fileno()
        if not os.path.samestat(expected, os.fstat(fd)):
            raise ValueError("generated config changed")
        _run(output, step, iroha, "taira", "public-reset", command, "--config-fd", fd,
             *options, "--output", target, pass_fds=(fd,))
    _file(target)


def _project_validators(output: Path, bin_dir: Path, commit: str, identity: str,
                        base_port: int) -> list[str]:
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
        _project_config(output, bin_dir / "iroha", role, "materialize-validator-config",
                        source, target, "--localnet-dir", network, "--validator", role,
                        "--network-id", identity, "--operator-public-key", report["public_key"],
                        "--genesis-file", f"/srv/taira/{role}/releases/{commit}/genesis/genesis.json",
                        "--torii-bind-address", f"127.0.0.1:{base_port + index}")
        projected.append(str(target))
    return projected


def _validator_rows(path: Path) -> list[dict]:
    _file(path)
    rows = json.loads(path.read_bytes())
    if (not isinstance(rows, list) or [row["slug"] for row in rows] != list(SLUGS)
            or any(len({row[key] for row in rows}) != 4 for key in ("account_id", "peer_id"))):
        raise ValueError("Inrou requires four distinct generated validator and peer identities")
    return rows


def _project_clients(output: Path, iroha: Path, identity: str, base_port: int,
                     origins: tuple[str, ...]) -> tuple[Path, list[Path], Path]:
    """Keep generated clients intact and project only their routes for the public edge."""
    clients = output / "clients"
    runtime = clients / "runtime-client.toml"
    validators = [clients / f"validator-client-{i}.toml" for i in range(1, 5)]
    for path in (runtime, *validators):
        _file(path)
    manifest = clients / "validator-clients.json"
    rows = _validator_rows(manifest)
    probes = tuple(f"http://127.0.0.1:{base_port + i}/" for i in range(4))
    generated = probes if base_port != 8080 else DEFAULT_ORIGINS
    if any(row["probe_origin"] != probes[i] or row["torii_origin"] != generated[i]
           for i, row in enumerate(rows)):
        raise ValueError("native validator client routes differ from the generated network")
    if generated == origins:
        return runtime, validators, manifest

    target = output / "public-clients"
    target.mkdir(mode=0o700)
    _directory(target)
    def rebase(source: Path, before: str, after: str) -> Path:
        destination = target / source.name
        _project_config(output, iroha, f"rebase-{source.stem}", "client-config-rebase",
                        source, destination, "--config-source-path", source,
                        "--expected-network-id", identity, "--network-id", identity,
                        "--expected-torii-url", before, "--torii-url", after)
        return destination

    if base_port != 8080:
        runtime = rebase(runtime, probes[0], RESET_ORIGIN + "/")
    for i, row in enumerate(rows):
        if generated[i] != origins[i]:
            validators[i] = rebase(validators[i], generated[i], origins[i])
        row["torii_origin"] = origins[i]
    manifest = target / manifest.name
    with os.fdopen(os.open(manifest, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600),
                   "w", encoding="utf-8") as published:
        json.dump(rows, published, separators=(",", ":"))
        published.write("\n")
        published.flush()
        os.fsync(published.fileno())
    return runtime, validators, manifest


def _stage_inrou(output: Path, iroha: Path, workspace: Path,
                 runtime: Path, manifest: Path) -> None:
    """Bind the canary's signed stage to the final four validator configs."""
    rows = _validator_rows(manifest)
    placements = []
    for row in rows:
        placements.extend(("--placement-target", f"{row['account_id']},{row['peer_id']}"))
    # Assembly checks this stage against the dedicated canary, not the faucet signer.
    _run(output, "inrou-stage", iroha, "--config", runtime,
         "taira", "inrou-stage", "--mode", "deploy",
         "--container", workspace / "container_manifest.json",
         "--service", workspace / "service_manifest.json", "--bundle-file", workspace / "bundle.tgz",
         "--sorafs-retention-epoch", int(time.time()) + 30 * 24 * 60 * 60,
         *placements, "--stage-dir", output / "inrou-stage",
         "--bind-validator-config-dir", output / "configs", "--json")
    _directory(output / "inrou-stage")
    _file(output / "inrou-stage/receipt.json")


def prepare_genesis(output: Path, bin_dir: Path, commit: str, inrou_dir: Path,
                    source_manifest: Path, *, base_port: int = 8080,
                    public_origins: tuple[str, ...] | list[str] | None = None,
                    sccp_operator: str | None = None, fhe_governor: str | None = None) -> dict:
    """Create fresh host-local keys, genesis, clients, Inrou stage and initial units.

    The host worker has already authenticated the imported release and published
    the native source manifest in this new run. It retains the parent directory
    after deployment since the installed units refer to generated signer files.
    """
    if (type(base_port) is not int or not 1 <= base_port <= 65532
            or base_port != 8080 and any(port in range(1337, 1341) or port in range(8080, 8084)
                                         or port == 8088 or port in range(ALTERNATE_P2P_PORT, ALTERNATE_P2P_PORT + 4)
                                         for port in range(base_port, base_port + 4))):
        raise ValueError("expected four non-overlapping Taira Torii ports")
    origins = DEFAULT_ORIGINS if public_origins is None else tuple(public_origins)
    if (len(origins) != 4 or any(not isinstance(url, str)
            or not re.fullmatch(r"https://[a-z0-9.-]+(?::[1-9][0-9]{0,4})?/", url)
            for url in origins) or len(set(origins)) != 4):
        raise ValueError("expected four distinct public HTTPS validator origins")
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
        "network", "sccp-reset-history", "canary-key", "public-inputs", "clients", "public-clients", "configs",
        "operator.key", "inrou-stage", "units-initial", "beacon-inputs.json", "units-beacon",
    )):
        raise ValueError("fresh Taira genesis requires a new runtime directory")
    iroha = bin_dir / "iroha"
    _workspace(output, iroha, inrou_dir)
    # Native client preparation checks the exact generated API and P2P slots.
    # Only that producer needs the staged layout. Validator state remains on the serving paths.
    p2p_port = 1337 if base_port == 8080 else ALTERNATE_P2P_PORT
    layout = () if base_port == 8080 else (
        "--staging-root", output, "--staging-api-base-port", base_port, "--staging-p2p-base-port", p2p_port,
    )
    network_id = _generate(output, bin_dir, base_port, p2p_port, sccp_operator, fhe_governor)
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
         "--public-inputs-dir", public, "--canary-key-dir", canary, "--output-dir", clients, *layout)
    _directory(clients)
    token = network / "runtime/onboarding.token"
    _file(token)
    _file(clients / "faucet-policy.json")
    runtime, validator_clients, manifest = _project_clients(output, iroha, network_id, base_port, origins)
    configs = _project_validators(output, bin_dir, commit, network_id, base_port)
    _stage_inrou(output, iroha, inrou_dir, runtime, manifest)
    return {
        "qualification_scope": "full_inrou", "network": str(network), "network_id": network_id,
        "genesis_hash": record["genesis_hash"], "public_inputs": str(public),
        "canary_key_dir": str(canary), "runtime_client": str(runtime),
        "validator_clients": [str(path) for path in validator_clients],
        "validator_clients_file": str(manifest),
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
