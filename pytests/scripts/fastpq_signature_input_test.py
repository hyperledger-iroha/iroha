"""Compare the payment signature equations with both public Iroha entry points.

Build iroha_data_model and Fastpq first. CARGO_TARGET_DIR selects the local
debug build. FASTPQ_CRYPTO_RLIB can pin the exact iroha_crypto library.
The samples fixture also validates the signed transaction through Rust.
"""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess

import pytest

from pytests.scripts.fastpq_payload_wire_test import (
    LEAN, ROOT, digest, samples, unpack, wrap,
)


def rust_oracle(directory):
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    explicit = os.environ.get("FASTPQ_CRYPTO_RLIB")
    if explicit:
        library = Path(explicit).resolve()
    else:
        libraries = sorted(
            (target / "debug/deps").glob("libiroha_crypto-*.rlib"),
            key=lambda p: p.stat().st_mtime_ns, reverse=True,
        )
        if not libraries:
            pytest.skip("requires a local cargo build of iroha_crypto")
        library = libraries[0]
    deps = library.parent if library.parent.name == "deps" else library.parent / "deps"
    binary = directory / "signature-oracle"
    subprocess.run([
        "rustc", "--edition=2024", "--crate-name", "fastpq_signature_input",
        LEAN / "tools/FastpqSignatureInputOracle.rs", "-L", f"dependency={deps}",
        "--extern", f"iroha_crypto={library}", "-o", binary,
    ], cwd=ROOT, check=True, timeout=1200)
    return binary


def replay(directory, lines):
    if not shutil.which("lake"):
        pytest.skip("requires lake")
    name = "FastpqSignatureInput"
    path = directory / "Replay.lean"
    path.write_text(f"import {name}\ndef main := Fastpq.Security.SignatureInput.cli\n")
    env = os.environ.copy()
    env["LEAN_PATH"] = os.pathsep.join([
        str(directory),
        subprocess.check_output(["lake", "env", "printenv", "LEAN_PATH"], cwd=LEAN,
                                text=True, timeout=1200).strip(),
    ])
    subprocess.run([
        "lake", "env", "lean", "--root=tools", "-o", directory / f"{name}.olean",
        f"tools/{name}.lean",
    ], cwd=LEAN, env=env, check=True, timeout=1200)
    return subprocess.check_output(
        ["lake", "env", "lean", "--run", path], cwd=LEAN,
        env=env, input=lines, text=True, timeout=1200,
    ).splitlines()


def test_signature_input(samples, tmp_path):
    oracle = rust_oracle(tmp_path)
    cases = []
    for wire, _ in samples.values():
        field, body, _, witness = unpack(wire[1:], 4)
        (sequence,) = unpack(field, 1)
        assert sequence[:8] == (64).to_bytes(8, "little")
        signature = b"".join(unpack(sequence[8:], 64))
        assert len(signature) == 64
        key = witness[-32:]
        msg = bytes.fromhex(digest(body))
        entry = bytes.fromhex(digest(bytes(4) + wrap(body)))
        cases.extend([(key, msg, signature, True), (key, entry, signature, False)])

    key, msg, signature, _ = cases[0]
    order = 2**252 + 27742317777372353535851937790883648493
    prime = 2**255 - 19
    for other in (signature[:-1], signature + b"\x00", bytes(64),
                  (1).to_bytes(32, "little") + signature[32:],
                  signature[:32] + order.to_bytes(32, "little")):
        cases.append((key, msg, other, False))
    for other in (key[:-1], key + b"\x00"):
        cases.append((other, msg, signature, False))
    for sign in (0, 1):
        for y in (0, 1, 2, *range(prime - 2, 2**255)):
            other = (y + sign * 2**255).to_bytes(32, "little")
            cases.append((other, msg, bytes(64), False))
    for i in range(64):
        other = hashlib.sha256(f"public input {i}".encode()).digest()
        cases.append((other, msg, bytes(64), False))

    lines = "".join(f"{k.hex()}\t{m.hex()}\t{s.hex()}\n" for k, m, s, _ in cases)
    rust = subprocess.check_output([oracle], input=lines, text=True, timeout=120).splitlines()
    expected = []
    for (k, m, s, admitted), row in zip(cases, rust, strict=True):
        strict, parsed, verdict = row.split("\t")
        assert verdict == str(admitted).lower()
        sha = (hashlib.sha512(s[:32] + k + m).hexdigest()
               if len(k) == 32 and len(s) == 64 else "-")
        expected.append("\t".join((strict, parsed, sha, verdict)))
    assert replay(tmp_path, lines) == expected
    print(f"{len(cases)} comparisons including {len(samples)} signed transactions")
