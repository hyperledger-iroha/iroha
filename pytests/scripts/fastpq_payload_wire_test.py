"""Replay six real Rust-signed transfers against the Lean compact payload codec.

Build iroha_data_model and Fastpq first. CARGO_TARGET_DIR selects the debug
build. FASTPQ_DATA_MODEL_RLIB and FASTPQ_VERSION_RLIB can point to specific
compatible libraries. The Rust oracle verifies signatures. The Lean CLI
compares the structural projections and the canonical unsigned bytes.
"""

import base64
import hashlib
import os
from pathlib import Path
import shutil
import subprocess

import pytest


ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"
MAX64 = 2**64 - 1
UNIT = 10**28
LIMITS = f"0={125 * UNIT // 100},1={5 * UNIT // 1000}"
# Signed amount, scope, nonce, gas, transaction sequence, expiry height and fee limits.
EXPECTED = {
    "fixture": (10 * UNIT, "-", 13, "-", "-", "-", "-"),
    "minimal": (1, "-", "-", "-", "-", "-", "-"),
    "replay": (128 * UNIT, "-", 99, "-", 42, 1000, "-"),
    "fees": (1475 * UNIT // 100, "-", 2**32 - 1, 250000, 43, 1001, LIMITS),
    "scoped": (12345 * UNIT // 1000, 7, 2, 250000, 44, 1002, LIMITS),
    "wide": (2**64 * UNIT, MAX64, "-", "-", MAX64, MAX64, "-"),
}


def compile_oracle(directory):
    """Try installed versions in newest-first order. Rustc checks crate identity."""
    if not shutil.which("rustc"):
        pytest.skip("requires rustc")
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    model = Path(os.environ.get(
        "FASTPQ_DATA_MODEL_RLIB", target / "debug/libiroha_data_model.rlib",
    )).resolve()
    deps = model.parent if model.parent.name == "deps" else model.parent / "deps"
    version = os.environ.get("FASTPQ_VERSION_RLIB")
    versions = [Path(version).resolve()] if version else sorted(
        deps.glob("libiroha_version-*.rlib"), key=lambda p: p.stat().st_mtime_ns, reverse=True,
    )
    if not model.exists() or not versions:
        if version or "FASTPQ_DATA_MODEL_RLIB" in os.environ:
            pytest.fail("missing requested iroha_data_model or iroha_version rlib")
        pytest.skip("requires a local cargo build of iroha_data_model")
    binary = directory / "payload-oracle"
    failures = []
    for candidate in versions:
        built = subprocess.run(
            [
                "rustc", "--edition=2024", "--crate-name", "fastpq_payload_oracle",
                LEAN / "tools/FastpqPayloadOracle.rs", "-L", f"dependency={deps}",
                "--extern", f"iroha_data_model={model}", "--extern", f"iroha_version={candidate}",
                "-o", binary,
            ],
            cwd=ROOT, capture_output=True, text=True, timeout=1200,
        )
        if built.returncode == 0:
            return binary
        failures.append(f"{candidate}: {built.stderr}")
    pytest.fail("\n".join(failures))


def compact(n):
    prefix = bytearray()
    while n >= 128:
        prefix.append(128 + n % 128)
        n //= 128
    return bytes(prefix) + bytes([n])


def wrap(value):
    return compact(len(value)) + value


def pack(*values):
    return b"".join(wrap(v) for v in values)


def unpack(data, count):
    """Read a known count, independently checking minimal prefixes and EOF."""
    result = []
    for _ in range(count):
        n = shift = 0
        for pos, b in enumerate(data[:10]):
            n += (b & 127) << shift
            if b < 128:
                break
            shift += 7
        else:
            raise AssertionError("invalid field count or length")
        assert compact(n) == data[:pos + 1]
        data = data[pos + 1:]
        assert n <= len(data)
        result.append(data[:n])
        data = data[n:]
    assert not data
    return result


def digest(data):
    h = bytearray(hashlib.blake2b(data, digest_size=32).digest())
    h[-1] |= 1
    return h.hex()


@pytest.fixture(scope="module")
def samples(tmp_path_factory):
    directory = tmp_path_factory.mktemp("payload-wire")
    oracle = compile_oracle(directory)
    fixture = ROOT / "fixtures/norito_rpc/iroha_compact_hash_vector.properties"
    props = dict(line.split("=", 1) for line in fixture.read_text().splitlines())
    original = base64.b64decode(props["versioned.base64"], validate=True)
    assert hashlib.sha256(original).hexdigest() == props["versioned.sha256"]
    path = directory / "transfer.bin"
    path.write_bytes(original)
    output = subprocess.check_output([oracle, path], cwd=ROOT, timeout=120, text=True)
    rows = {}
    for line in output.splitlines():
        label, wire, payload, charged, metered, signing, entry = line.split("\t")
        assert label not in rows
        signed = bytes.fromhex(wire)
        body = bytes.fromhex(payload)
        assert signed[0] == 1
        sig, inner, bundle, witness = unpack(signed[1:], 4)
        assert inner == body and bundle == b"\x00"
        assert signed == b"\x01" + pack(sig, body, bundle, witness)
        assert int(charged) == len(signed) - 1 + 40
        assert len(witness) == 50
        assert int(metered) == len(body) + 40 + len(witness)
        if label == "fixture":
            assert (int(charged), int(metered)) == (646, 501)
        fields = unpack(body, 9)
        assert body == pack(*fields)
        key = witness[-32:]
        account = bytes([4, 1]) + hashlib.blake2b(
            bytes([4, 0, 1, 32]) + key, digest_size=48, person=b"iroha:acct:id:v1",
        ).digest()
        assert fields[1] == (50).to_bytes(8, "little") + account
        intent = bytes(4) + wrap(body)
        assert signing == digest(body) and entry == digest(intent)
        if label == "fixture":
            assert signed == original
            assert signing == props["payload.prehash"]
            assert entry == props["canonical.hash"]
        rows[label] = (signed, [payload, charged, metered, intent.hex(), *map(str, EXPECTED[label])])
    assert list(rows) == list(EXPECTED)
    return rows


def replay(lines):
    if not shutil.which("lake"):
        pytest.skip("requires lake")
    cmd = ["lake", "env", "lean", "--run", "tools/FastpqPayloadReplay.lean"]
    result = subprocess.run(
        cmd, input="\n".join(lines) + "\n", text=True, capture_output=True,
        cwd=LEAN, timeout=1200,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    parsed = [line.split("\t") for line in result.stdout.splitlines()]
    assert [row[0] for row in parsed] == [line.split("\t", 1)[0] for line in lines]
    return {name: rest for name, *rest in parsed}


def test_signed_payloads(samples):
    """Only oracle-verified originals participate in the positive comparison."""
    actual = replay([f"{name}\t{wire.hex()}" for name, (wire, _) in samples.items()])
    for name, (_, expected) in samples.items():
        assert actual[name] == expected, name


def test_unsigned_ascii():
    """JSON separators are valid here, but are not canonical metadata bytes."""
    accepted = {
        b"0": 0, b"1": 1, b"42": 42, b" \t42\r\n": 42,
        str(MAX64).encode(): MAX64, b"\n18446744073709551615 ": MAX64,
    }
    rejected = (
        b" ", b"+1", b"-1", b"-0", b"00", b"042", b"1.0", b"1e3", b'"42"',
        b"4 2", b"0x10", b"42\x00", b"\x0b1", b"1\x0c", b"18446744073709551616",
    )
    cases = {f"ok{i}": (bs, str(n)) for i, (bs, n) in enumerate(accepted.items())}
    cases.update({f"bad{i}": (bs, "reject") for i, bs in enumerate(rejected)})
    actual = replay([f"{tag}\tu64\t{bs.hex()}" for tag, (bs, _) in cases.items()])
    assert actual == {tag: [expected] for tag, (_, expected) in cases.items()}


def test_reject_noncanonical_and_out_of_profile(samples):
    """These cases test the structural reader only. No mutated message is signed."""
    wire = samples["fees"][0]
    sig, payload, bundle, witness = unpack(wire[1:], 4)
    fields = unpack(payload, 9)
    network, authority, time, exe, ttl, nonce, payment, entries, _ = fields

    def change(index, value):
        changed = fields.copy()
        changed[index] = value
        return wire[:1] + pack(sig, pack(*changed), bundle, witness)

    def sequence(*items):
        return len(items).to_bytes(8, "little") + pack(*items)

    def metadata(*pairs):
        return sequence(*(pack(wrap(k), wrap(wrap(v))) for k, v in pairs))

    def decimal(digits, scale=0):
        return pack(len(digits).to_bytes(4, "little") + digits, scale.to_bytes(4, "little"))

    limits, gas = unpack(unpack(payment[4:], 1)[0], 2)
    first, second = unpack(limits[8:], 2)
    kind, asset, amount = unpack(first, 3)

    def fee(k=kind, a=asset, q=amount, g=gas):
        body = pack(sequence(pack(k, a, q), second), g)
        return change(6, bytes(4) + wrap(body))

    expiry = (b"expires_at_height", b"1001")
    number = (b"tx_sequence", b"43")
    assert metadata(expiry, number) == entries
    assert fee() == wire and amount == decimal(b"\x7d", 2)
    assert ttl[:2] == gas[:2] == b"\x01\x08" and nonce[:2] == b"\x01\x04"
    assert wire[1:3] == b"\x8a\x01"
    bad_crc = bytearray(exe)
    bad_crc[exe.index(b"NRT0") + 31] ^= 1
    cases = {
        "version": b"\x02" + wire[1:],
        "truncated": wire[:-1],
        "trailing": wire + b"\x00",
        "overlong": wire[:1] + b"\x8a\x81\x00" + wire[3:],
        "domain": change(0, b"\x01" + network[1:]),
        "unmarked": change(0, network[:-1] + bytes([network[-1] & 254])),
        "authority_length": change(1, (49).to_bytes(8, "little") + authority[8:]),
        "authority_header": change(1, authority[:8] + b"\x00" + authority[9:]),
        "timestamp": change(2, time[:-1]),
        "instruction_crc": change(3, bytes(bad_crc)),
        "missing_ttl": change(4, b"\x00"),
        "zero_ttl": change(4, ttl[:2] + bytes(8)),
        "zero_nonce": change(5, nonce[:2] + bytes(4)),
        "other_payer": change(6, b"\x01" + payment[1:]),
        "unknown_charge": fee(k=(2).to_bytes(4, "little")),
        "bad_uuid": fee(a=asset[:13] + b"\x00" + asset[14:]),
        "negative": fee(q=decimal(b"\x80")),
        "redundant_sign": fee(q=decimal(b"\x7f\x00")),
        "redundant_scale": fee(q=decimal(b"\x0a", 1)),
        "large_scale": fee(q=decimal(b"\x01", 29)),
        "zero_gas": fee(g=gas[:2] + bytes(8)),
        "duplicate": change(7, metadata(expiry, number, number)),
        "reordered": change(7, metadata(number, expiry)),
        "extra_key": change(7, metadata(expiry, (b"other", b"1"), number)),
        "attachment": change(8, b"\x01\x00"),
    }
    for label, value in [
        ("leading_space", b" 43"), ("trailing_space", b"43\n"),
        ("leading_zero", b"043"), ("bad_utf8", b"\xff"),
        ("overflow", b"18446744073709551616"),
    ]:
        cases[label] = change(7, metadata(expiry, (number[0], value)))
    assert len(set(cases.values()) | {wire}) == len(cases) + 1
    actual = replay([f"{label}\t{raw.hex()}" for label, raw in cases.items()])
    assert actual == {label: ["reject"] for label in cases}


def test_payment_digests(samples, tmp_path):
    """Compare the Lean hash core with Rust payments and independent boundary digests."""
    if not shutil.which("lake"):
        pytest.skip("requires lake")
    env = os.environ.copy()
    env["LEAN_PATH"] = os.pathsep.join([
        str(tmp_path),
        subprocess.check_output(["lake", "env", "printenv", "LEAN_PATH"], cwd=LEAN,
                                text=True, timeout=1200).strip(),
    ])
    for name in ("FastpqHashWriter", "FastpqBlakeCore"):
        subprocess.run(
            ["lake", "env", "lean", "--root=tools", "-o", str(tmp_path / f"{name}.olean"),
             f"tools/{name}.lean"], env=env, cwd=LEAN, check=True, timeout=1200,
        )
    rows, expected = [], []
    for wire, _ in samples.values():
        _, payload, _, _ = unpack(wire[1:], 4)
        fields = unpack(payload, 9)
        rows.append("payment\t" + wire.hex())
        # The fixture setup already checked the Rust hashes and exact account bytes.
        expected.append("\t".join((digest(payload), digest(bytes(4) + wrap(payload)),
                                   fields[1][8:].hex())))
    for n in (0, 1, 7, 8, 31, 32, 63, 64, 127, 128, 129, 255, 256, 257, 511, 512, 513, 4096):
        data = bytes(i % 251 for i in range(n))
        rows.append("message\t" + data.hex())
        expected.append(digest(data))
    rows += ["message\ta", "message\tgg", "payment\t00", "missing"]
    expected += ["reject"] * 4
    result = subprocess.run(
        ["lake", "env", "lean", "--run", "tools/FastpqDigest.lean"], env=env,
        input="\n".join(rows) + "\n", text=True, capture_output=True, cwd=LEAN, timeout=1200,
    )
    assert result.returncode == 0, result.stdout + result.stderr
    assert result.stdout.splitlines() == expected
