"""Read the funded SORA Parliament SDK goldens using the Python Norito implementation.

These descriptors cover only the three literal cases in the test. The live
authority for admission, enactment and asset movements remains in Core.
"""
import hashlib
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
LIMITS = fields(*([U64] * 8), U32, U64, U64)
ACCOUNT = codec.seq(codec.u8())
MANDATE = fields(
    ID, ID, U64, codec.option(ID), ID, U64, U64, U64, U32, U32, CURRENCY,
    LIMITS, fields(*([ID] * 7)), *([ACCOUNT] * 5), NONE, NONE,
)
REQUEST = fields(ID, ID, ID, ID, U64, U32)
RECEIPT = fields(ID, ID, ID, ID, ID, U64, U64, U32, fields(*([U64] * 17)), NONE)


def digest(frame):
    value = bytearray(hashlib.blake2b(frame, digest_size=32).digest())
    value[-1] |= 1
    return bytes(value)


class ParliamentWire(unittest.TestCase):
    def read(self, case, name, adapter):
        data = (FIXTURES / f"parliament_{case}_v1.nrt").read_bytes()
        schema = SchemaDescriptor.type_name(SCHEMA + name)
        frame, _ = header.NoritoHeader.decode(data, expected_schema_hash=schema.hash_bytes())
        self.assertEqual(frame.flags, header.COMPACT_LEN)
        decoded = codec.decode(data, adapter, schema=schema, layout=header.WireLayout.CURRENT)
        self.assertEqual(codec.encode(decoded, schema, adapter, flags=header.COMPACT_LEN), data)
        for position in (6, 28, 39, len(data) - 1):
            corrupted = bytearray(data)
            corrupted[position] ^= 1
            with self.assertRaises(NoritoError):
                codec.decode(bytes(corrupted), adapter, schema=schema, layout=header.WireLayout.CURRENT)
        return decoded, digest(data)

    def test_funded_terms(self):
        m, _ = self.read("funded", "MandateV1", MANDATE)
        self.assertEqual(m[:5], (bytes([1])*32, bytes([2])*32, 1, None, bytes([3])*32))
        self.assertEqual(m[5:10], (10, 500, 450, 0, 1))
        self.assertEqual(m[10][1], 0)
        self.assertEqual(m[11], (0, 0, 5000, 2000, 600, 0, 1000, 40, 180, 100, 180))
        rules = [bytes([i]) * 32 for i in range(4, 11)]
        rules[1] = digest(b"iroha.governance.economics.confirmed.v1")
        self.assertEqual(m[12], tuple(rules))
        self.assertEqual(len({bytes(role) for role in m[13:18] if len(role) == 50}), 5)
        self.assertEqual(m[18:], (None, None))

    def test_prefunding_and_receipt(self):
        m, mandate = self.read("funded", "MandateV1", MANDATE)
        op, request = self.read("administration", "OperationV1", REQUEST)
        receipt, _ = self.read("receipt", "FacilityReceiptV1", RECEIPT)
        self.assertEqual(op, (m[1], mandate, m[1], bytes([14])*32, 0, 1))
        self.assertEqual(receipt[:8], (request, m[1], mandate, m[1], op[3], m[5], 1, 0))
        self.assertEqual(receipt[8], (0,)*11 + (180, 180) + (0,)*4)
        self.assertIsNone(receipt[9])


if __name__ == "__main__":
    unittest.main()
