"""Install the disposable validators' first threshold beacon using the native Rust ceremony."""

import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def private_copy(source, dest, mode=0o600):
    with source.open("rb") as reader, dest.open("xb") as writer:
        os.fchmod(writer.fileno(), mode)
        shutil.copyfileobj(reader, writer, 1024 * 1024)
        writer.flush()
        os.fsync(writer.fileno())


def install(net, daemon, conductor):
    """Run the H2–4 ceremony, verify its H5 receipt, and stage each original credential."""
    # The operator checks every ancestor of its input and output. A private home directory
    # provides that boundary even on hosts where the default temporary root is world writable.
    with tempfile.TemporaryDirectory(prefix=".iroha-makoto-beacon-", dir=Path.home()) as temp:
        stage = Path(temp).resolve()
        manifest = stage / "genesis.json"
        signed = stage / "genesis.signed.nrt"
        client = stage / "client.toml"
        executable = stage / "iroha3d"
        for name in (manifest.name, signed.name, client.name, "genesis.expected_hash"):
            private_copy(net / name, stage / name)
        private_copy(daemon, executable, 0o700)
        peers = {}
        for index in range(4):
            original = net / f"peer{index}.toml"
            config = stage / original.name
            # The conductor derives a launch file in a per-seat subdirectory.
            # Both names must resolve the same independently pinned genesis hash.
            source = original.read_text()
            document = tomllib.loads(source)
            if document["genesis"]["expected_hash_file"] != "genesis.expected_hash":
                raise ValueError("unexpected generated genesis pin path")
            text, count = re.subn(r'^expected_hash_file = "genesis\.expected_hash"$',
                                  "expected_hash_file = " + json.dumps(str(stage / "genesis.expected_hash")),
                                  source, flags=re.MULTILINE)
            if count != 1:
                raise ValueError("missing generated genesis pin")
            with config.open("x") as out:
                os.fchmod(out.fileno(), 0o600)
                out.write(text)
            data_dir = Path(document["data_dir"])
            if data_dir != (net / f"nodes/peer{index}").resolve():
                raise ValueError("unexpected validator data directory")
            peers[config] = data_dir / "secrets" / "beacon.cred"
        genesis = json.loads(manifest.read_text())
        network_id = (stage / "genesis.expected_hash").read_text().strip()
        result = stage / "ceremony"
        command = [conductor, "--daemon", executable, "--daemon-sha256", sha256(executable),
                   "--input-dir", stage, "--output-root", result, "--chain-id", "makoto-local-observer",
                   "--network-id", network_id, "--chain-discriminant", str(genesis["chain_discriminant"]),
                   "--genesis-manifest", manifest, "--manifest-sha256", sha256(manifest),
                   "--genesis-signed", signed, "--signed-genesis-sha256", sha256(signed),
                   "--client-config", client]
        for config in peers:
            command.extend(["--validator-config", config])
        subprocess.run(command, check=True, stdout=subprocess.DEVNULL, cwd=stage)
        receipt = json.loads((result / "install-applied.json").read_text())
        if (receipt["schema"] != "iroha.operator.genesis-beacon.install-applied.v1"
                or receipt["chain_id"] != "makoto-local-observer" or receipt["network_id"] != network_id
                or receipt["install_height"] != 5
                or receipt["install_applied"] is not True or len(receipt["seats"]) != 4):
            raise ValueError("native ceremony did not certify the four-seat genesis installation")
        credentials = []
        for seat in receipt["seats"]:
            config = Path(seat["initial_config_path"])
            dest = peers.pop(config)
            credential = Path(seat["credential_path"])
            if (not credential.resolve(strict=True).is_relative_to(result)
                    or sha256(credential) != seat["credential_sha256"]):
                raise ValueError("seat credential differs from the applied native ceremony")
            credentials.append((credential, dest))
        if peers:
            raise ValueError("missing installed validator credential")
        for credential, dest in credentials:
            private_copy(credential, dest)
            directory = os.open(dest.parent, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
