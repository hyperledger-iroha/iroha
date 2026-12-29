"""Replay the Ed25519 SHA-512 call using the locked release dependencies.

Build `cargo test --locked --release -p iroha_crypto --lib --no-run` and
`(cd formal/lean && lake build Fastpq)` first. Select a clean release build
with CARGO_TARGET_DIR. A supplied LEAN_PATH may contain the prebuilt tools.
"""

import base64
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tomllib

import pytest

from pytests.scripts.fastpq_payload_wire_test import LEAN, ROOT, digest, unpack


TOOLS = LEAN / "tools"
CRATES = {
    "sha2": "0.11.1",
    "graviola": "0.4.5",
    "curve25519-dalek": "5.1.0",
}


def tool_modules(paths):
    """Visit local tool imports in build order. Lake supplies the Fastpq.* library."""
    seen = set()

    def visit(source):
        for name in re.findall(r"^import (Fastpq\w+)$", source.read_text(), re.MULTILINE):
            if name in seen:
                continue
            seen.add(name)
            if any((p / f"{name}.olean").is_file() for p in paths):
                continue
            yield from visit(TOOLS / f"{name}.lean")
            yield name

    yield from visit(TOOLS / "FastpqShaReplay.lean")


def oracle(directory):
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    deps = target / "release/deps"
    if not deps.is_dir() and "CARGO_TARGET_DIR" not in os.environ:
        pytest.skip("requires a release build of iroha_crypto")
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
    binary = directory / "sha_replay"
    command = [
        "rustc", "--edition=2024", "--crate-name=fastpq_sha_replay", "-O",
        TOOLS / "FastpqShaReplay.rs", "-L", f"dependency={deps}", "-o", binary,
    ]
    for name, version in CRATES.items():
        assert any(p["name"] == name and p["version"] == version for p in lock)
        crate = name.replace("-", "_")
        # sha2 0.10 and 0.11 can both be present. Select by rustc's actual source paths.
        candidates = []
        for lib in deps.glob(f"lib{crate}-*.rlib"):
            inputs = deps / (lib.stem[3:] + ".d")
            if inputs.is_file() and f"/{name}-{version}/src/lib.rs:" in inputs.read_text():
                candidates.append(lib)
        if not candidates and "CARGO_TARGET_DIR" not in os.environ:
            pytest.skip(f"requires a release build with {name} {version}")
        assert len(candidates) == 1, f"use a clean release target for {name} {version}"
        lib = candidates[0]
        print(hashlib.sha256(lib.read_bytes()).hexdigest(), lib.name, version)
        command.extend(["--extern", f"{crate}={lib}"])
    subprocess.run(command, cwd=ROOT, check=True, timeout=120)
    return binary


def replay(directory, lines, lanes):
    env = os.environ.copy()
    prebuilt = env.get("LEAN_PATH")
    if prebuilt:
        lean = ["lean"]
    else:
        lean = ["lake", "env", "lean"]
        env["LEAN_PATH"] = subprocess.check_output(
            ["lake", "env", "printenv", "LEAN_PATH"], text=True, cwd=LEAN, timeout=120,
        ).strip()
    paths = [Path(p) for p in env["LEAN_PATH"].split(os.pathsep) if p]
    env["LEAN_PATH"] = os.pathsep.join([str(directory), env["LEAN_PATH"]])
    for name in tool_modules(paths if prebuilt else []):
        subprocess.run([
            *lean, "-j1", "--root=tools", "-o", directory / f"{name}.olean",
            TOOLS / f"{name}.lean",
        ], cwd=LEAN, env=env, check=True, timeout=1200)
    inputs = directory / "sha-input.tsv"
    inputs.write_text(lines)
    env["FASTPQ_SHA_INPUT"] = str(inputs)
    env["FASTPQ_SHA_LANES"] = "--lanes" if lanes else ""
    return subprocess.check_output(
        [*lean, "-j1", TOOLS / "FastpqShaReplay.lean"],
        cwd=LEAN, env=env, text=True, timeout=120,
    ).splitlines()


def signed_row():
    path = ROOT / "fixtures/norito_rpc/iroha_compact_hash_vector.properties"
    vector = dict(line.split("=", 1) for line in path.read_text().splitlines())
    wire = base64.b64decode(vector["versioned.base64"], validate=True)
    assert hashlib.sha256(wire).hexdigest() == vector["versioned.sha256"]
    field, payload, _, witness = unpack(wire[1:], 4)
    (sequence,) = unpack(field, 1)
    assert sequence[:8] == (64).to_bytes(8, "little")
    signature = b"".join(unpack(sequence[8:], 64))
    assert len(signature) == 64 and digest(payload) == vector["payload.prehash"]
    return signature, witness[-32:], bytes.fromhex(vector["payload.prehash"])


def test_sha_replay(tmp_path):
    rust = oracle(tmp_path)
    print(subprocess.check_output(["rustc", "-V"], cwd=ROOT, text=True).strip())
    rows = [signed_row(), (bytes(96),), (bytes([255]) * 96,),
            tuple(bytes([i]) for i in range(96))]
    for i in range(97):
        raw = hashlib.shake_256(f"FASTPQ SHA replay {i}".encode()).digest(96)
        rows.append((raw[:i], b"", raw[i:]))
    lines = "".join("\t".join(x.hex() for x in row) + "\n" for row in rows)
    result = subprocess.check_output([rust], input=lines, text=True, timeout=120).splitlines()
    order = 2**252 + 27742317777372353535851937790883648493
    for i, row in enumerate(rows):
        raw = row[0][:32] + row[1] + row[2] if i == 0 else b"".join(row)
        sha = hashlib.sha512(raw).digest()
        reduced = int.from_bytes(sha, "little") % order
        assert result[i] == sha.hex() + reduced.to_bytes(32, "little").hex()
    lanes = len(result) - len(rows)
    assert lanes in (0, 8192)
    assert replay(tmp_path, lines, lanes) == result
    print(f"{len(rows)} complete digests and reduced challenges including one signed transfer.")
    print(f"{len(rows)} mapped ARM64 challenge digests using three 32-byte updates.")
    print(f"4753 three-way updates of the signed transcript, {lanes} native ARM lane pairs.")
    print("Output SHA-256", hashlib.sha256("\n".join(result).encode()).hexdigest())
