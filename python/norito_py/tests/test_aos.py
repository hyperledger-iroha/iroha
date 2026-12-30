# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Wire layouts and validation for adaptive Norito array-of-struct rows."""

import unittest

from norito import aos


class AosTests(unittest.TestCase):
    def test_row_layouts_and_boundaries(self) -> None:
        first = 0x0807060504030201
        for shape, values, fields in (
            ("str", ("雪", ""), ("03 e99baa", "00")),
            ("bytes", (b"\xff", b""), ("01 ff", "00")),
            ("optstr", ("", None), ("01 00", "00")),
            ("optu32", (None, 0), ("00", "01 00000000")),
            ("enum", (("name", "雪"), ("code", 0xFFFFFFFF)), ("00 03 e99baa", "01 ffffffff")),
        ):
            with self.subTest(shape=shape):
                encode = getattr(aos, f"encode_rows_u64_{shape}_bool")
                decode = getattr(aos, f"decode_rows_u64_{shape}_bool")
                version = b"" if shape == "enum" else b"\x01"
                rows = [(first, values[0], False), (0, values[1], True)]
                wire = (
                    b"\x02"
                    + version
                    + bytes.fromhex(
                        f"0102030405060708 {fields[0]} 00 0000000000000000 {fields[1]} 01"
                    )
                )
                self.assertEqual(encode(rows), wire)
                self.assertEqual(decode(wire), rows)
                self.assertEqual(decode(wire[:-1] + b"\xff"), rows)
                self.assertEqual(encode([]), b"\x00" + version)
                self.assertEqual(decode(encode([])), [])
                for end in range(len(wire)):
                    with self.assertRaises(ValueError, msg=f"truncated at {end}"):
                        decode(wire[:end])
                with self.assertRaises(ValueError):
                    decode(wire + b"\x00")
                with self.assertRaisesRegex(ValueError, "row count"):
                    decode(b"\xff" * 9 + b"\x01" + wire[1:])

    def test_multibyte_count_and_utf8_byte_length(self) -> None:
        rows = [(0, "é" * 64, True)] * 128
        row = bytes(8) + b"\x80\x01" + b"\xc3\xa9" * 64 + b"\x01"
        wire = b"\x80\x01\x01" + row * 128
        self.assertEqual(aos.encode_rows_u64_str_bool(rows), wire)
        self.assertEqual(aos.decode_rows_u64_str_bool(wire), rows)

    def test_rejects_invalid_tags_and_versions(self) -> None:
        for decode in (aos.decode_rows_u64_optstr_bool, aos.decode_rows_u64_optu32_bool):
            with self.assertRaises(ValueError):
                decode(b"\x01\x01" + bytes(8) + b"\x02\x00")
        with self.assertRaises(ValueError):
            aos.decode_rows_u64_enum_bool(b"\x01" + bytes(8) + b"\x02\x00\x00")
        with self.assertRaises(ValueError):
            aos.encode_rows_u64_enum_bool([(0, ("other", 3), True)])
        with self.assertRaises(ValueError):
            aos.decode_rows_u64_str_bool(b"\x00\x02")

    def test_rejects_invalid_text_and_lengths(self) -> None:
        for decode, prefix in (
            (aos.decode_rows_u64_str_bool, b"\x01\x01" + bytes(8)),
            (aos.decode_rows_u64_optstr_bool, b"\x01\x01" + bytes(8) + b"\x01"),
            (aos.decode_rows_u64_enum_bool, b"\x01" + bytes(8) + b"\x00"),
        ):
            with self.subTest(codec=decode.__name__):
                with self.assertRaises(UnicodeDecodeError):
                    decode(prefix + b"\x01\xff\x00")
                for length in (b"\x80\x00", b"\xff" * 9 + b"\x01"):
                    with self.assertRaises(ValueError):
                        decode(prefix + length + b"\x00")
