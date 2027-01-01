"""Compare Rust transaction admission rules and selected hash inputs with Lean.

Run after lake build Fastpq.Security.TransactionAuth. Point CARGO_TARGET_DIR
at an existing debug build of the workspace's Norito for the framing test.
The signed wire test builds the Lean module that it imports.
The Rust probes stop at the hashing boundary. The compact transfer vector
uses its public witness and signature for independent verification.
"""

import ast
import base64
import hashlib
from importlib import import_module
from itertools import product
import os
from pathlib import Path
import shutil
import subprocess

import pytest

ROOT = Path(__file__).resolve().parents[2]
LEAN = ROOT / "formal/lean"
MODEL = "tools/FastpqTransactionReplay.lean"
TX = "crates/iroha_core/src/tx.rs"
SIGNED = "crates/iroha_data_model/src/transaction/signed.rs"
COMMIT = "crates/iroha_data_model/src/account/commitment.rs"
CURVE = "crates/iroha_data_model/src/account/curve.rs"
HASH = "crates/iroha_crypto/src/hash.rs"


@pytest.fixture
def item(monkeypatch):
    if not shutil.which("rustc") or not shutil.which("lake"):
        pytest.skip("requires rustc and lake")
    if not (LEAN / ".lake/build/lib/lean/Fastpq/Security/TransactionAuth.olean").is_file():
        pytest.skip("requires lake build Fastpq.Security.TransactionAuth")
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    catalog = import_module("isi_catalog")
    return lambda path, name: catalog.rust_item(f"{path}::{name}")[2]


def region(source, first, following):
    start = source.index(first)
    return source[start:source.index(following, start)]


def run(tmp_path, rust, *, flags=(), args=()):
    src, binary = tmp_path / "replay.rs", tmp_path / "replay"
    src.write_text(rust, encoding="utf-8")
    subprocess.run(
        ["rustc", "--edition=2024", src, *flags, "-o", binary],
        check=True, cwd=ROOT, timeout=1200,
    )
    actual = subprocess.check_output([binary], text=True, timeout=60).splitlines()
    model = subprocess.check_output(
        ["lake", "env", "lean", "--run", MODEL, *args], text=True, cwd=LEAN, timeout=120,
    ).splitlines()
    assert actual == model
    return actual


RULES = r"""
//! Typed inputs to the account framing, admission and sequence branches.
#![allow(dead_code)]
use std::{collections::BTreeMap, time::Duration};
#[derive(Clone, Copy)]
enum Algorithm { Ed25519 }
struct CurveId(u8);
impl CurveId {
    // CURVE
    const fn from_algorithm(algorithm: Algorithm) -> Self {
        match algorithm { /* ED */ }
    }
}
#[derive(Clone, Copy)]
enum AccountClass { SingleKey, Multisig, Protocol }
impl AccountClass {
    // CLASS
}
struct AccountIdBytes([u8; 50]);
impl AccountIdBytes {
    // ASSEMBLE
}
struct Hash([u8; 32]);
impl Hash {
    const LENGTH: usize = 32;
    // MARKER
}
#[derive(Debug)]
enum CommitmentInputError { KeyTooLong }
// FRAMING

struct Tx(Option<u64>);
impl Tx {
    fn creation_time(&self) -> Duration { Duration::from_millis(10) }
    fn time_to_live(&self) -> Option<Duration> { self.0.map(Duration::from_millis) }
}
struct Limits;
impl Limits {
    fn max_time_to_live_ms(&self) -> std::num::NonZeroU64 {
        std::num::NonZeroU64::new(100).unwrap()
    }
}
enum AcceptTransactionFail {
    TransactionInTheFuture { creation_time_ms: u128, now_ms: u128, max_clock_drift_ms: u128 },
    TransactionExpired { expires_at_ms: u128, now_ms: u128 },
    TransactionLimit(TransactionLimitError),
}
struct TransactionLimitError { reason: String }
fn time(tx: &Tx, now: Duration) -> Result<(), AcceptTransactionFail> {
    let limits = Limits;
    let max_clock_drift = Duration::from_nanos(500_000);
    // CLOCK
    // TTL
    Ok(())
}

enum ValidationFail { NotPermitted(String) }
enum TransactionRejectionReason { Validation(ValidationFail) }
struct World { tx_sequences: BTreeMap<u64,u64> }
struct State { world: World }
fn update(require_sequence: bool, old: Option<u64>, tx_sequence_value: Option<u64>)
    -> Result<Option<u64>, TransactionRejectionReason>
{
    let authority = &42u64;
    let state_transaction = State {
        world: World { tx_sequences: old.map(|n| (*authority,n)).into_iter().collect() },
    };
    // SEQUENCE
    Ok(sequence_to_commit)
}
fn main() {
    assert_eq!(ACCOUNT_ID_PERSONALIZATION, b"iroha:acct:id:v1");
    let bytes: Vec<u8> = (0..32).collect();
    let mut input = vec![];
    write_single_key(&mut input, Algorithm::Ed25519, &bytes).unwrap();
    // Keep the exact preimage visible in place of the digest.
    let mut capture = [0u8; 48];
    capture[..input.len()].copy_from_slice(&input);
    let curve = CurveId::from_algorithm(Algorithm::Ed25519).as_u8();
    println!("{:?}", AccountIdBytes::assemble(AccountClass::SingleKey, curve, &capture).0);
    println!("{:?}", Hash::prehashed([42; 32]).0);
    for ttl in [None, Some(1), Some(100), Some(101)] {
        for now in [9499999,9500000,10000000,11000000,11000001,110000000,110000001] {
            println!("{}", time(&Tx(ttl), Duration::from_nanos(now)).is_ok());
        }
    }
    let values = [None, Some(0), Some(1), Some(2), Some(u64::MAX)];
    for required in [false,true] {
        for prev in values {
            for seq in values {
                match update(required, prev, seq) {
                    Err(_) => println!("reject"),
                    Ok(None) => println!("retain"),
                    Ok(Some(n)) => println!("write {n}"),
                }
            }
        }
    }
}
"""


def test_commitment_clock_and_sequence(item, tmp_path):
    """Exercise exact deadlines, one-nanosecond excursions and stale optional sequences."""
    curve = item(CURVE, "pub const fn from_algorithm(")
    envelope = item(TX, "fn validate_common_envelope(")
    early = item(TX, "fn pre_signature_checks_with_len<")
    execution = item(TX, "pub(crate) fn validate_stateful_admission(")
    framing = (
        "const ACCOUNT_ID_LEN:", "const ACCOUNT_ID_DIGEST_LEN:",
        "const ACCOUNT_ID_NORM_VERSION:", "const ACCOUNT_ID_PERSONALIZATION:",
        "const HEADER_VERSION:", "const CONTROLLER_SINGLE_KEY_TAG:",
        "const CONTROLLER_SINGLE_KEY_EXTENDED_TAG:", "trait PreimageSink {",
        "impl PreimageSink for Vec<u8> {", "fn write_single_key(",
    )
    rust = (
        RULES.replace("// CURVE", item(CURVE, "const ED25519:") + item(CURVE, "fn as_u8("))
        .replace("/* ED */", region(curve, "Algorithm::Ed25519 =>", "Algorithm::Secp256k1 =>"))
        .replace("// CLASS", item(COMMIT, "fn bits(") + item(COMMIT, "fn header("))
        .replace("// ASSEMBLE", item(COMMIT, "fn assemble(class:"))
        .replace("// MARKER", item(HASH, "pub fn prehashed(mut hash:"))
        .replace("// FRAMING", "\n".join(item(COMMIT, name) for name in framing))
        .replace("// CLOCK", region(envelope, "if tx.creation_time()", "tx.payload().validate_"))
        .replace("// TTL", region(early, "let ttl = tx.time_to_live()", "let (referenced,"))
        .replace("// SEQUENCE", region(execution, "let mut sequence_to_commit", "#[cfg("))
    )
    observed = run(tmp_path, rust)
    expected = [str([4, 1, 4, 0, 1, 32, *range(32), *([0] * 12)]), str([42] * 31 + [43])]
    instants = (9_499_999, 9_500_000, 10_000_000, 11_000_000, 11_000_001, 110_000_000, 110_000_001)
    for ttl, now in product((None, 1, 100, 101), instants):
        valid = ttl is not None and ttl <= 100 and 9500000 <= now <= (10 + ttl) * 1000000
        expected.append(str(valid).lower())
    values = (None, 0, 1, 2, 2**64 - 1)
    for required, old, seq in product((False, True), values, values):
        advance = seq is not None and (old is None or seq > old)
        expected.append(f"write {seq}" if advance else "reject" if required else "retain")
    assert observed == expected


FRAMING = r"""
//! The hash sinks return the exact bytes they receive for comparison.
use std::{io::Write, marker::PhantomData};
struct Hash(Vec<u8>);
impl Hash {
    fn new(bytes: &[u8]) -> Self { Self(bytes.to_vec()) }
}
struct HashWriter(Vec<u8>);
impl HashWriter {
    fn new() -> Self { Self(Vec::new()) }
    fn finalize(self) -> Hash { Hash(self.0) }
}
impl Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}
struct HashOf<T>(Hash, PhantomData<T>);
impl<T> From<HashOf<T>> for Hash {
    fn from(h: HashOf<T>) -> Self { h.0 }
}
impl<T> HashOf<T> {
    fn from_untyped_unchecked(hash: Hash) -> Self { Self(hash, PhantomData) }
}
impl<T: norito::codec::Encode> HashOf<T> {
    // TYPED
}
#[derive(Debug)]
enum TransactionSignatureError { MessageUnencoded(()) }
struct EncodeRefusal;
impl EncodeRefusal { fn classify(_: &norito::Error) {} }
// SIGNATURE
// FIELD
type TransactionPayload = EncodedField<'static>;
// EXTERNAL
struct TransactionEntrypoint;
mod isi {
    pub struct TransferBox;
    impl TransferBox {
        pub fn as_any(&self) -> &dyn std::any::Any { self }
    }
}
mod asset { pub mod instructions { pub struct TransferAsset; } }
enum Executable { Instructions(Box<[isi::TransferBox]>), Other }
struct Signed(TransactionPayload, Executable);
impl Signed {
    fn instructions(&self) -> &Executable { &self.1 }
    fn payload(&self) -> &TransactionPayload { &self.0 }
    // ENTRY
}
static BODY: [u8; 16384] = {
    let mut bytes = [0; 16384];
    let mut i = 0;
    while i < bytes.len() { bytes[i] = i as u8; i += 1; }
    bytes
};
fn main() {
    for n in [1,127,128,255,256,2042,2043,16383,16384] {
        let mut tx = Signed(EncodedField(&BODY[..n]), Executable::Instructions(Box::new([isi::TransferBox])));
        let signed = signed_message_hash(tx.payload()).unwrap().0.0;
        let external = tx.compute_entrypoint_hash().unwrap().0.0;
        // Force the streaming path on exactly the same pre-encoded payload.
        tx.1 = Executable::Other;
        assert_eq!(external, tx.compute_entrypoint_hash().unwrap().0.0);
        println!("{signed:?}");
        println!("{external:?}");
    }
}
"""


def test_signature_and_execution_input_bytes(item, tmp_path):
    """Cover compact prefix boundaries and the 2048-byte scratch rollover."""
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    deps = target / "debug/deps"
    libraries = list(deps.glob("libnorito-*.rlib"))
    if not libraries:
        pytest.skip("set CARGO_TARGET_DIR to a compiled Norito debug target")
    lib = max(libraries, key=lambda path: path.stat().st_mtime_ns)
    rust = (
        FRAMING.replace("// TYPED", item(HASH, "pub fn try_new(value: &T)"))
        .replace("// SIGNATURE", item(SIGNED, "fn signed_message_hash<"))
        .replace("// ENTRY", item(SIGNED, "fn compute_entrypoint_hash("))
    )
    for slot, ty in (("FIELD", "EncodedField"), ("EXTERNAL", "ExternalEntrypointRef")):
        declaration = item(SIGNED, f"struct {ty}<")
        serializer = item(SIGNED, f"impl norito::core::SerializePayload for {ty}<")
        rust = rust.replace(f"// {slot}", declaration + serializer)
    observed = run(
        tmp_path, rust, args=("frames",),
        flags=("-L", f"dependency={deps}", "--extern", f"norito={lib}"),
    )
    lengths = (1, 127, 128, 255, 256, 2042, 2043, 16383, 16384)
    assert len(observed) == 2 * len(lengths)
    for n, direct, external in zip(lengths, observed[::2], observed[1::2]):
        body = [i % 256 for i in range(n)]
        prefix = []
        while n >= 128:
            prefix.append(128 + n % 128)
            n //= 128
        assert direct == str(body)
        assert external == str([0, 0, 0, 0, *prefix, n, *body])


def compact_fields(data, count):
    """Read exactly count compact fields and require minimal u64 length prefixes."""
    fields = []
    pos = 0
    for _ in range(count):
        size = 0
        for shift in range(0, 64, 7):
            if pos == len(data):
                raise ValueError("truncated length")
            digit = data[pos]
            pos += 1
            size |= (digit & 127) << shift
            if digit < 128:
                if shift and digit == 0:
                    raise ValueError("overlong length")
                break
        else:
            raise ValueError("unterminated length")
        if size >= 2**64 or size > len(data) - pos:
            raise ValueError("invalid field length")
        fields.append(data[pos:pos + size])
        pos += size
    if pos != len(data):
        raise ValueError("trailing bytes")
    return fields


def marked_hash(data):
    digest = bytearray(hashlib.blake2b(data, digest_size=32).digest())
    digest[-1] |= 1
    return bytes(digest)


@pytest.fixture
def transfer_wire():
    path = ROOT / "fixtures/norito_rpc/iroha_compact_hash_vector.properties"
    props = dict(line.split("=", 1) for line in path.read_text().splitlines())
    assert props["source.fixture"] == "transfer_asset"
    wire = base64.b64decode(props["versioned.base64"], validate=True)
    assert len(wire) == int(props["versioned.bytes"]) == 607 and wire[0] == 1
    assert hashlib.sha256(wire).hexdigest() == props["versioned.sha256"]
    return props, wire


def verify_public_signature(tmp_path, key, signature, message, other):
    """Use the published Ed25519 key, with a negative control on the external hash."""
    try:
        from cryptography.exceptions import InvalidSignature
        from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    except ImportError:
        openssl = shutil.which("openssl")
        if not openssl:
            pytest.skip("requires cryptography or OpenSSL with Ed25519 support")
        # RFC 8410 SubjectPublicKeyInfo for the 32-byte public witness.
        public = tmp_path / "public.der"
        public.write_bytes(bytes.fromhex("302a300506032b6570032100") + key)
        proof = tmp_path / "signature.bin"
        proof.write_bytes(signature)
        target = tmp_path / "message.bin"
        for data, expected in ((message, 0), (other, 1)):
            target.write_bytes(data)
            result = subprocess.run(
                [openssl, "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER",
                 "-inkey", public, "-sigfile", proof, "-in", target],
                capture_output=True, timeout=30,
            )
            assert result.returncode == expected, result.stderr
    else:
        signer = Ed25519PublicKey.from_public_bytes(key)
        signer.verify(signature, message)
        with pytest.raises(InvalidSignature):
            signer.verify(signature, other)


@pytest.fixture
def decoded_transfer(transfer_wire):
    """Independently check the fields, authority commitment, signature target and identity."""
    props, wire = transfer_wire
    primary, payload, bundle, witness = compact_fields(wire[1:], 4)
    assert len(payload) == 411 and bundle == b"\x00"
    domain, authority, created, instructions, ttl, nonce, fee, metadata, attachments = (
        compact_fields(payload, 9)
    )
    assert domain[:5] == bytes.fromhex("0000000020") and len(domain) == 37
    assert len(created) == 8 and ttl[:2] == b"\x01\x08" and nonce[:2] == b"\x01\x04"
    assert b"iroha.transfer" in instructions and fee[:4] == bytes(4)
    assert metadata == bytes(8) and attachments == b"\x00"

    (encoded_signature,) = compact_fields(primary, 1)
    assert encoded_signature[:8] == (64).to_bytes(8, "little")
    elements = compact_fields(encoded_signature[8:], 64)
    assert all(len(b) == 1 for b in elements)
    signature = b"".join(elements)
    assert witness[:4] == bytes(4)
    algorithm, public = compact_fields(witness[4:], 2)
    assert algorithm == bytes(4) and public[:8] == (32).to_bytes(8, "little")
    key = public[8:]
    assert len(key) == 32 and any(key)
    commitment = hashlib.blake2b(
        bytes([4, 0, 1, 32]) + key, digest_size=48, person=b"iroha:acct:id:v1",
    ).digest()
    assert authority == (50).to_bytes(8, "little") + bytes([4, 1]) + commitment

    prefix = bytes([len(payload) % 128 + 128, len(payload) // 128])
    assert prefix.hex() == props["compact.length.hex"]
    assert (bytes(4) + prefix).hex() == props["canonical.prefix.hex"]
    signed = marked_hash(payload)
    external = marked_hash(bytes(4) + prefix + payload)
    assert signed.hex() == props["payload.prehash"]
    assert external.hex() == props["canonical.hash"]
    return wire, signature, payload, key, signed, external


def test_compact_transfer_signature(decoded_transfer, tmp_path):
    """The published signature verifies on the marked bare payload digest."""
    _, signature, _, key, signed, external = decoded_transfer
    verify_public_signature(tmp_path, key, signature, signed, external)


def test_compact_transfer_wire_in_lean(decoded_transfer, tmp_path):
    """Pass the original wire and the same fields with a nonminimal length to Lean."""
    if not shutil.which("lake"):
        pytest.skip("requires lake")
    wire, signature, payload, key, _, _ = decoded_transfer
    path = tmp_path / "transfer.bin"
    path.write_bytes(wire)
    # The tool imports this module; "lake env" does not build it.
    subprocess.run(["lake", "build", "Fastpq.Security.SignedWire"], cwd=LEAN, check=True)
    command = ["lake", "env", "lean", "--run", "tools/FastpqSignedWireReplay.lean", path]
    result = subprocess.run(command, cwd=LEAN, capture_output=True, text=True, timeout=120)
    assert result.returncode == 0, result.stdout + result.stderr
    lines = result.stdout.splitlines()
    marker = lines.index("Matched 607 signed bytes, 411 payload bytes.")
    parsed = [bytes(ast.literal_eval(line)) for line in lines[marker + 1:]]
    assert parsed == [signature, payload, key]

    # Both prefixes denote 138. The second uses a redundant zero group.
    assert wire[1:3] == bytes.fromhex("8a01")
    overlong = wire[:1] + bytes.fromhex("8a8100") + wire[3:]
    with pytest.raises(ValueError, match="overlong length"):
        compact_fields(overlong[1:], 4)
    path.write_bytes(overlong)
    rejected = subprocess.run(command, cwd=LEAN, capture_output=True, text=True, timeout=120)
    assert rejected.returncode != 0
    assert "Rejected noncanonical signed envelope." in rejected.stdout + rejected.stderr
