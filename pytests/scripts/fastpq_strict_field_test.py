"""Compare the Lean 64-bit strict field with the locked Fiat/Iroha build.

Run after building iroha_crypto and Fastpq. CARGO_TARGET_DIR selects the
debug build. FASTPQ_CRYPTO_RLIB, FASTPQ_FIAT_RLIB and FASTPQ_HEX_RLIB
can select specific libraries when multiple builds share the target.
"""

import hashlib
import os
from pathlib import Path
import shutil
import struct
import subprocess

import pytest

ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"
B = 2**51
P = 2**255 - 19


def build_oracle(tmp):
    deps = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve() / "debug/deps"
    flags = []
    for crate, label in (("iroha_crypto", "CRYPTO"), ("fiat_crypto", "FIAT"), ("hex_literal", "HEX")):
        override = os.environ.get(f"FASTPQ_{label}_RLIB")
        if override:
            lib = Path(override).resolve()
        else:
            candidates = sorted(
                deps.glob(f"lib{crate}-*.rlib"), key=lambda f: f.stat().st_mtime_ns, reverse=True,
            )
            if not candidates:
                pytest.skip(f"requires a local debug build of {crate}")
            lib = candidates[0]
        flags.extend(["--extern", f"{crate}={lib}"])
    oracle = tmp / "strict-field"
    subprocess.run([
        "rustc", "--edition=2024", "--crate-name", "fastpq_strict_field",
        LEAN / "tools/FastpqStrictFieldOracle.rs", "-L", f"dependency={deps}", *flags,
        "-o", oracle,
    ], cwd=ROOT, check=True, timeout=1200)
    return oracle


def build_cli(tmp):
    env = os.environ.copy()
    env["LEAN_PATH"] = os.pathsep.join([
        str(tmp),
        subprocess.check_output(["lake", "env", "printenv", "LEAN_PATH"], cwd=LEAN,
                                text=True, timeout=1200).strip(),
    ])
    for name in ("FastpqSignatureInput", "FastpqStrictField", "FastpqStrictFieldBytes",
                 "FastpqStrictFieldPoint"):
        subprocess.run([
            "lake", "env", "lean", "--root=tools", "-o", tmp / f"{name}.olean",
            f"tools/{name}.lean",
        ], cwd=LEAN, env=env, check=True, timeout=1200)
    path = tmp / "Replay.lean"
    path.write_text("import FastpqStrictFieldPoint\ndef main := Fastpq.Security.StrictField.cli\n")
    return path, env


def vectors():
    # Include tight limb endpoints, the redundant encoding of zero, and
    # carries into every position. The oracle also triples both inputs.
    z = (0,) * 5
    redundant = (B - 19,) + (B - 1,) * 4
    saturated = (B,) * 5
    cases = [(z, z), (z, redundant), (redundant, z), (saturated, saturated), (z, saturated)]
    for i in range(5):
        for k in (1, B - 19, B - 1, B):
            a = tuple(k if j == i else 0 for j in range(5))
            cases.extend([(a, saturated), (saturated, a)])
    for i in range(40):
        digest = hashlib.shake_256(f"limbs {i}".encode()).digest(80)
        v = tuple(x % (B + 1) for x in struct.unpack("<10Q", digest))
        cases.append((v[:5], v[5:]))
    keys = [(y + sign * 2**255).to_bytes(32, "little") for sign in (0, 1)
            for y in (0, 1, *range(P - 1, 2**255))]
    keys.append(bytes.fromhex("58" + "66" * 31))
    assert len(keys) <= len(cases)
    for i, (x, y) in enumerate(cases):
        key = keys[i] if i < len(keys) else hashlib.sha256(f"key {i}".encode()).digest()
        yield key, x, y


def test_strict_field(tmp_path):
    if struct.calcsize("P") != 8:
        pytest.skip("the five-limb field is selected on 64-bit targets")
    if not shutil.which("rustc") or not shutil.which("lake"):
        pytest.skip("requires rustc and Lean")
    oracle = build_oracle(tmp_path)
    path, env = build_cli(tmp_path)
    rows = list(vectors())
    lines = "".join(f"{k.hex()}\t{','.join(map(str, x))}\t{','.join(map(str, y))}\n"
                    for k, x, y in rows)
    rust = subprocess.check_output([oracle], input=lines, text=True, timeout=120).splitlines()
    lean = subprocess.check_output(
        ["lake", "env", "lean", "--run", path], cwd=LEAN, env=env, input=lines,
        text=True, timeout=1200,
    ).splitlines()
    assert len(rust) == len(rows)
    assert lean == rust
    assert {line.split("\t")[0] for line in lean} == {"true", "false"}
    for (_, x, y), row in zip(rows, rust, strict=True):
        a = sum(d * B**i for i, d in enumerate(x))
        b = sum(d * B**i for i, d in enumerate(y))
        _, same, zero, _, *fields, power = row.split("\t")
        assert same == str((a - b) % P == 0).lower()
        assert zero == str(a % P == 0).lower()
        expected = (a, b, a + b, a - b, -a, 3*a, 9*a*b, 9*a*a)
        for field, n in zip(fields, expected, strict=True):
            assert field.split(":")[1] == (n % P).to_bytes(32, "little").hex()
        assert power == pow(a, (P - 5)//8, P).to_bytes(32, "little").hex()
    print(f"{len(rows)} strict-key and limb comparisons")
