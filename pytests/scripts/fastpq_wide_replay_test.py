"""Replay the Graviola 0.4.5 ARM64 scalar reduction and affine X negation.

Run on little-endian arm64 with the pinned crate in the local Cargo cache.
Set LEAN_PATH to the checked FastpqWideMachine, FastpqAffineLink and FastpqAffineNeg.
Use a matching lean on PATH. The Rust comparison requires no network or Cargo build.
"""

import hashlib
import io
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tomllib
from pathlib import Path

import pytest

from pytests.scripts.fastpq_sha_replay_test import ROOT, TOOLS, signed_row


ORDER = 2**252 + 27742317777372353535851937790883648493
PRIME = 2**255 - 19
WORD = 2**64
PACKAGE = "graviola-0.4.5"
CHECKSUM = "bc0377ccc5ef095424121430046e475cf06658e23475b1af526655cfad0b86b2"
SOURCES = {
    "low/macros.rs": "98d1cca73ff533ebaad1d29114fd4a9daa7a06965227f40580e3943593581cd7",
    "low/aarch64/bignum_mod_n25519.rs":
        "959e3db8953512477b623a1d0ba1d78e4393cbdfbae2278bfa6f2cea8f4e2d70",
    "low/aarch64/bignum_neg_p25519.rs":
        "1685d82e488b4288d2bee27ea816edd31d17d5e497d9f9507fc78cd80bf59eae",
}


def rust_oracle(tmp):
    """Compile only the three reviewed source files and the input reader."""
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())["package"]
    (crate,) = [p for p in lock if p["name"] == "graviola"]
    assert f"graviola-{crate['version']}" == PACKAGE and crate["checksum"] == CHECKSUM
    cargo = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    archives = sorted((cargo / "registry/cache").glob(f"*/{PACKAGE}.crate"))
    assert archives, f"missing {PACKAGE} in Cargo cache"
    data = archives[0].read_bytes()
    assert hashlib.sha256(data).hexdigest() == CHECKSUM
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for name, digest in SOURCES.items():
            content = archive.extractfile(f"{PACKAGE}/src/{name}").read()
            assert hashlib.sha256(content).hexdigest() == digest
            path = tmp / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)
            print(digest, name)
    binary = tmp / "wide_replay"
    rust = shutil.copyfile(TOOLS / "FastpqWideReplay.rs", tmp / "oracle.rs")
    subprocess.run(["rustc", "-O", "--edition=2024", rust, "-o", binary],
                   cwd=ROOT, check=True, timeout=120)
    # Match the actual inlined instructions in the newly compiled oracle.
    # The preceding thirteen words in the captured verifier prepare its stack.
    source = (TOOLS / "FastpqWideLink.lean").read_text()
    (table,) = re.findall(r"def text : List Nat := \[([^\]]+)\]", source)
    words = [int(s.strip(), 16) for s in table.split(",")]
    assert len(words) == 89
    code = b"".join(w.to_bytes(4, "little") for w in words[13:])
    image = binary.read_bytes()
    assert image.count(code) == 1
    print(hashlib.sha256(code).hexdigest(), "76 ARM64 instructions")

    # From the first LDP at 0x5c98 through the second STP at 0x5ce0.
    source = (TOOLS / "FastpqAffineLink.lean").read_text()
    assert "def source := 0x5c84" in source
    (table,) = re.findall(r"def text : List Nat := \[([^\]]+)\]", source)
    words = [int(s.strip(), 16) for s in table.split(",")]
    assert len(words) == 36
    code = b"".join(w.to_bytes(4, "little") for w in words[5:24])
    assert image.count(code) == 1
    assert hashlib.sha256(code).hexdigest() == (
        "f6e4a41052d97777696c2c0f912cc2e24a16b0510b7c51ef668ea8ca97375d18"
    )
    print(hashlib.sha256(code).hexdigest(), "19 ARM64 negation instructions")
    return binary


def vectors():
    sig, key, msg = signed_row()
    digest = hashlib.sha512(sig[:32] + key + msg).digest()
    cases = {int.from_bytes(digest, "little")}
    cases.update(int.from_bytes(hashlib.sha512(f"FASTPQ wide {i}".encode()).digest(), "little")
                 for i in range(1024))
    # Both sides of every bit boundary, including zero and the full 512-bit mask.
    cases.update(2**i + offset for i in range(513) for offset in (-1, 0, 1))
    for q in range(16):
        for unit in (2**252, ORDER):
            for offset in (-1, 0, 1):
                cases.add((q * unit + offset) << 256)
    # Place an exact prefix at each of the four loop iterations. The
    # quotient caps at WORD - 1 even when that prefix reaches 2^252.
    for remaining in range(4):
        for q in (0, 1, 2, 15, 16, 2**32, 2**63 - 1, 2**63, WORD - 1, WORD):
            for unit in (2**252, ORDER):
                for offset in (-1, 0, 1):
                    cases.add((q * unit + offset) << (64 * remaining))
        for prev in (2**252 - 1, 2**252, 2**252 + 1, ORDER - 1):
            for digit in (0, 1, WORD - 1):
                cases.add((prev * WORD + digit) << (64 * remaining))
    return sorted(n for n in cases if 0 <= n < 2**512)


def coverage(cases):
    """Classify the independently computed prefix residues for each round."""
    caps = [0] * 4
    borrows = [0] * 5
    for n in cases:
        current = n >> 256
        for i in range(5):
            if i:
                digit = (n >> (64 * (4 - i))) % WORD
                current = (current % ORDER) * WORD + digit
                caps[i - 1] += current // 2**252 >= WORD
            q = min(current // 2**252, WORD - 1)
            borrows[i] += current < q * ORDER
    assert all(0 < count < len(cases) for count in caps + borrows)
    assert {n >> 508 for n in cases} == set(range(16))
    print("Saturated estimates by loop iteration", caps)
    print("Masked additions by phase", borrows)


def coordinates():
    # Evaluate both sides of limb boundaries and of each possible borrow
    # through the three low limbs of p. Graviola requires reduced inputs.
    values = {0, 1, PRIME - 1}
    for bit in range(255):
        for center in (1 << bit, PRIME - (1 << bit)):
            values.update((center - 1, center, center + 1))
    for limb in range(1, 4):
        center = WORD**limb - 19
        values.update((center - 1, center, center + 1))
    for i in range(1024):
        raw = hashlib.sha256(f"FASTPQ affine {i}".encode()).digest()
        values.add(int.from_bytes(raw, "little") % PRIME)
    cases = sorted(n for n in values if 0 <= n < PRIME)
    assert cases[0] == 0 and cases[-1] == PRIME - 1
    borrows = {
        tuple(n % WORD**k > PRIME % WORD**k for k in range(1, 5)) for n in cases
    }
    assert borrows == {tuple(i < length for i in range(4)) for length in range(4)}
    return cases


def compare(rust, inputs, lines, expected):
    inputs.write_text(lines)
    actual = subprocess.check_output([rust], text=True, input=lines, timeout=120)
    assert actual == expected
    replay = subprocess.check_output(
        ["lean", "-j1", TOOLS / "FastpqWideReplay.lean"], text=True, timeout=120,
        env={**os.environ, "FASTPQ_WIDE_INPUT": str(inputs)},
    )
    assert replay == actual
    print("Input SHA-256", hashlib.sha256(lines.encode()).hexdigest())
    print("Output SHA-256", hashlib.sha256(actual.encode()).hexdigest())


def test_wide_replay(tmp_path):
    if platform.machine().lower() not in {"arm64", "aarch64"} or sys.byteorder != "little":
        pytest.skip("requires little-endian ARM64")
    if not os.environ.get("LEAN_PATH"):
        pytest.skip("requires FastpqWideMachine, FastpqAffineLink and FastpqAffineNeg on LEAN_PATH")
    rust = rust_oracle(tmp_path)
    cases = vectors()
    coverage(cases)
    assert len(cases) == 2841
    lines = "".join(n.to_bytes(64, "little").hex() + "\n" for n in cases)
    expected = "".join((n % ORDER).to_bytes(32, "little").hex() + "\n" for n in cases)
    compare(rust, tmp_path / "inputs.hex", lines, expected)
    print("Matched", len(cases), "complete 512-bit reductions against Python and Lean.")

    cases = coordinates()
    assert len(cases) == 2556
    lines = "".join("x " + n.to_bytes(32, "little").hex() + "\n" for n in cases)
    expected = "".join((-n % PRIME).to_bytes(32, "little").hex() + "\n" for n in cases)
    compare(rust, tmp_path / "coordinates.hex", lines, expected)
    print("Matched", len(cases), "canonical x-coordinate negations against Python and Lean.")
