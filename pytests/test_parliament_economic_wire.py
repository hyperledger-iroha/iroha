"""Cross-check SORA Parliament funding and reserve frames with Python Norito.

The descriptors cover the literal cases below. The live
authority for admission, enactment and asset movements remains in Core.
"""
import hashlib
import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "python/norito_py/src"))
from norito import codec, header
from norito.errors import NoritoError
from norito.schema import SchemaDescriptor

FIXTURES = ROOT / "fixtures/governance"
SCHEMA = "iroha_data_model::governance::economics::"


def fields(*members):
    return codec.tuple_adapter(*members, framed=True)


ID = codec.fixed_bytes(32, framed=True)
U64, U32 = codec.u64(), codec.u32()
NONE = codec.option(codec.bytes_())
CURRENCY = fields(codec.fixed_bytes(16, framed=True), U32)
LIMITS = fields(*([U64] * 8), U32, U64, U64, U64)
ACCOUNT = codec.seq(codec.u8())
MANDATE = fields(
    ID, ID, U64, codec.option(ID), ID, U64, U64, U64, U32, U32, CURRENCY,
    LIMITS, fields(*([ID] * 7)), *([ACCOUNT] * 5), NONE, NONE,
)
REQUEST = fields(ID, ID, ID, ID, U64, U32)
RECEIPT = fields(ID, ID, ID, ID, ID, U64, U64, U32, fields(*([U64] * 18)), NONE)


# Independent Python producer for the signed guidance inputs. The Rust model
# constructs its own equivalent values and compares the complete framed bytes.
I32, U16, BOOL = codec.i32(), codec.u16(), codec.bool_()
# Literal [u8; 32] fields use the derive's raw-byte path. The ID alias in
# the funded records above uses the generic array codec with framed elements.
COMMITMENT = codec.fixed_bytes(32)
RESERVES = fields(*([U64] * 5), U32, U16)
CAPITAL = fields(*([U64] * 10), BOOL, BOOL)
POLICY = fields(
    COMMITMENT, COMMITMENT, U64, U32, U32, U32, I32, I32, U32, U32, U16, U32, U32,
    codec.option(U32, framed=True), U64, RESERVES,
)
CLOSE = fields(
    COMMITMENT, COMMITMENT, COMMITMENT, U64, U64, U64, U64, BOOL, U64, U64, I32, I32, U32, I32,
    U64, U64, U64, CAPITAL, U64,
)
GUIDANCE = (
    ("path", "guidance::PathPolicyV1", POLICY, (
        bytes([1])*32, bytes([2])*32, 1150, 10000, 100, 3000, 400, 200, 1000,
        100, 5000, 200, 1000, 10000, 1, (100, 100, 100, 100, 100, 1, 5000),
    )),
    ("close", "guidance::ObservationV1", CLOSE, (
        bytes([1])*32, bytes([2])*32, bytes([3])*32, 4, 1, 20, 30, False,
        100, 1000, 400, 200, 1000, -200, 1, 100, 100,
        (1400, 100, 300, 800, 10, 20, 20, 200, 0, 0, True, False), 0,
    )),
)


# Enum tags are raw u32s under CURRENT. The stage carries no fields.
# The offset agreement has no foreign party. Each consent covers the
# original reviewer and last exclusive custodian height.
OFFSET = codec.tuple_adapter(U32, fields(U64, U64))
REVIEW_TERMS = fields(
    ID, ID, ID, U64, ID, ID, ID, U64, ID, ID, ID, codec.option(ID), U32, OFFSET,
)
PLANT = (
    ("commission", "ActionV1", codec.tuple_adapter(U32, fields(ID)), (31, (bytes([79]) * 32,))),
    ("commissioning", "StageV1", U32, 9),
    ("review_terms", "guidance::SettlementTermsV1", REVIEW_TERMS, (
        bytes([230])*32, bytes([231])*32, bytes([232])*32, 20,
        bytes([246])*32, bytes([244])*32, bytes([233])*32, 24,
        bytes([245])*32, bytes([242])*32, bytes([243])*32, None, 0, (2, (12_000, 200)),
    )),
)


def wire_flags(name):
    # CURRENT advertises compact lengths only if a prefix was emitted.
    # StageV1 is a bare u32. The other examples all have framed fields.
    return 0 if name == "StageV1" else header.COMPACT_LEN


def digest(frame):
    value = bytearray(hashlib.blake2b(frame, digest_size=32).digest())
    value[-1] |= 1
    return bytes(value)


class ParliamentWire(unittest.TestCase):
    def read(self, case, name, adapter):
        data = (FIXTURES / f"parliament_{case}_v1.nrt").read_bytes()
        schema = SchemaDescriptor.type_name(SCHEMA + name)
        frame, _ = header.NoritoHeader.decode(data, expected_schema_hash=schema.hash_bytes())
        self.assertEqual(frame.flags, wire_flags(name))
        decoded = codec.decode(data, adapter, schema=schema, layout=header.WireLayout.CURRENT)
        self.assertEqual(codec.encode(decoded, schema, adapter, flags=wire_flags(name)), data)
        for position in (6, 28, 39, len(data) - 1):
            corrupted = bytearray(data)
            corrupted[position] ^= 1
            with self.assertRaises(NoritoError):
                codec.decode(bytes(corrupted), adapter, schema=schema, layout=header.WireLayout.CURRENT)
        return decoded, digest(data)

    def test_guidance_terms_and_close(self):
        for case, name, adapter, expected in GUIDANCE:
            with self.subTest(case=case):
                actual, _ = self.read(case, name, adapter)
                self.assertEqual(actual, expected)

    def test_plant_action_and_waiting_stage(self):
        for case, name, adapter, expected in PLANT:
            with self.subTest(case=case):
                actual, _ = self.read(case, name, adapter)
                self.assertEqual(actual, expected)

    def test_funded_terms(self):
        m, _ = self.read("funded", "MandateV1", MANDATE)
        self.assertEqual(m[:5], (bytes([1])*32, bytes([2])*32, 1, None, bytes([3])*32))
        self.assertEqual(m[5:10], (10, 500, 450, 0, 1))
        self.assertEqual(m[10][1], 0)
        self.assertEqual(m[11], (0, 0, 5000, 2000, 600, 0, 1000, 40, 180, 240, 100, 180))
        rules = [bytes([i]) * 32 for i in range(4, 11)]
        rules[1] = digest(b"iroha.governance.economics.confirmed.v1")
        self.assertEqual(m[12], tuple(rules))
        self.assertEqual(len({bytes(role) for role in m[13:18] if len(role) == 50}), 5)
        self.assertEqual(m[18:], (None, None))

    def test_facility_read_is_bound_to_the_same_signer_as_private_participation(self):
        vectors = json.loads((FIXTURES / "economic_reads_v1.json").read_text())
        facility = fields(COMMITMENT, U64, ID, ACCOUNT, NONE, U64)
        own = fields(COMMITMENT, U64, ID, ACCOUNT, NONE)
        projections = {}
        for row in vectors["reads"] + vectors["foreign"]:
            if row["name"] not in ("facility", "own_participation"):
                continue
            kind = "FacilityReadV1" if row["name"] == "facility" else "OwnParticipationReadV1"
            schema = SchemaDescriptor.type_name(SCHEMA + "reads::" + kind)
            raw = bytes.fromhex(row["frame_hex"])
            adapter = facility if row["name"] == "facility" else own
            observed = codec.decode(raw, adapter, schema=schema, layout=header.WireLayout.CURRENT)
            self.assertIsNone(observed[4])
            if row["name"] == "facility":
                self.assertEqual(observed[5], 0)
            key = (row.get("identity"), row["name"])
            self.assertNotIn(key, projections)
            projections[key] = observed[:4]
        base = projections[None, "facility"]
        self.assertEqual(base[1], int(vectors["height"]))
        self.assertEqual(base[2], bytes.fromhex(vectors["id"]))
        self.assertEqual(len(projections), 8)
        for identity, positions in [(None, []), ("network", [0]), ("subject", [2]), ("account", [3])]:
            item = projections[identity, "facility"]
            self.assertEqual(item, projections[identity, "own_participation"])
            self.assertEqual([i for i in range(4) if base[i] != item[i]], positions)

    def test_prefunding_and_receipt(self):
        m, mandate = self.read("funded", "MandateV1", MANDATE)
        op, request = self.read("administration", "OperationV1", REQUEST)
        receipt, _ = self.read("receipt", "FacilityReceiptV1", RECEIPT)
        self.assertEqual(op, (m[1], mandate, m[1], bytes([14])*32, 0, 1))
        self.assertEqual(receipt[:8], (request, m[1], mandate, m[1], op[3], m[5], 1, 0))
        self.assertEqual(receipt[8], (0,)*11 + (180, 180) + (0,)*5)
        self.assertIsNone(receipt[9])


if __name__ == "__main__":
    if sys.argv[1:] in (["--write-guidance"], ["--write-plant"]):
        examples = PLANT if sys.argv[1] == "--write-plant" else GUIDANCE
        for case, name, adapter, values in examples:
            wire = codec.encode(values, SchemaDescriptor.type_name(SCHEMA + name),
                                adapter, flags=wire_flags(name))
            (FIXTURES / f"parliament_{case}_v1.nrt").write_bytes(wire)
    else:
        unittest.main()
