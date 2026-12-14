# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Shared offset, UTF-8, and padding rules for NCB column readers."""

import unittest

from norito import columnar as col


class ColumnarTests(unittest.TestCase):
    def test_id_count_must_fit_the_remaining_input(self) -> None:
        for desc, minimum in [(col.DESC_U64_STR_BOOL, 16), (col.DESC_U64_DELTA_STR_BOOL, 9)]:
            for count, size in [(2, minimum - 1), (4096, 8)]:
                with self.subTest(descriptor=desc, count=count):
                    header = count.to_bytes(4, "little") + bytes([desc, 0, 0, 0])
                    with self.assertRaisesRegex(ValueError, "IDs"):
                        col.decode_ncb_u64_str_bool(header + bytes(size))

    def test_id_and_flag_padding_must_be_zero(self) -> None:
        for n in (1, 7, 8, 9):
            with self.subTest(count=n):
                rows = [(i, "x", True) for i in range(n)]
                body = col.encode_ncb_u64_str_bool(rows)
                self.assertEqual(col.decode_ncb_u64_str_bool(body), rows)
                bad = bytearray(body)
                bad[5] = 1
                with self.assertRaisesRegex(ValueError, "padding"):
                    col.decode_ncb_u64_str_bool(bytes(bad))
                if n % 8:
                    bad = bytearray(body)
                    bad[-1] |= 1 << (n % 8)
                    with self.assertRaisesRegex(ValueError, "flag padding"):
                        col.decode_ncb_u64_str_bool(bytes(bad))

    def test_name_offsets_cover_whole_characters_in_each_layout(self) -> None:
        first, second = "雪abcdefg", "京hijklmn"
        plain = [(10, first, True), (11, second, False)]
        repeated = plain * 3
        optional = [plain[0], (12, None, False), plain[1]]
        variants = [
            (10, col.EnumName(first), True),
            (11, col.EnumCode(3), False),
            (12, col.EnumName(second), True),
        ]
        dictionary = col.encode_ncb_u64_str_bool(repeated)
        self.assertEqual(dictionary[4], col.DESC_U64_DICT_STR_BOOL)
        cases = [
            (col.decode_ncb_u64_str_bool, col.encode_ncb_u64_str_bool(plain), plain),
            (col.decode_ncb_u64_str_bool, dictionary, repeated),
            (col.decode_ncb_u64_optstr_bool, col.encode_ncb_u64_optstr_bool(optional), optional),
        ]
        for use_dict in (False, True):
            body = col.encode_ncb_u64_enum_bool(variants, use_name_dict=use_dict)
            cases.append((col.decode_ncb_u64_enum_bool, body, variants))

        for decode, body, rows in cases:
            with self.subTest(descriptor=body[4]):
                self.assertEqual(decode(body), rows)
                # All five layouts store two names and three little-endian offsets.
                blob = (first + second).encode()
                table = body.index(blob) - 12
                invalid = [(0, 3), (1, 1), (2, 3), (2, len(blob) - 1), (2, 0xFFFFFFFF)]
                for index, value in invalid:
                    with self.subTest(index=index, value=value):
                        bad = bytearray(body)
                        pos = table + 4 * index
                        bad[pos : pos + 4] = value.to_bytes(4, "little")
                        with self.assertRaises(ValueError):
                            decode(bytes(bad))

    def test_enum_name_padding_is_zero_even_without_codes(self) -> None:
        rows = [(1, col.EnumName("x"), True), (2, col.EnumCode(7), False)]
        for n in (1, 2):
            for use_dict in (False, True):
                for delta in (False, True):
                    with self.subTest(n=n, dictionary=use_dict, code_delta=delta):
                        body = col.encode_ncb_u64_enum_bool(
                            rows[:n], use_name_dict=use_dict, use_code_delta=delta
                        )
                        self.assertEqual(col.decode_ncb_u64_enum_bool(body), rows[:n])
                        padding = body.index(b"x\0\0\0") + 1
                        bad = bytearray(body)
                        bad[padding] = 1
                        with self.assertRaisesRegex(ValueError, "padding"):
                            col.decode_ncb_u64_enum_bool(bytes(bad))

    def test_presence_padding_is_relative_to_the_optional_column(self) -> None:
        for encode, decode, first, last in (
            (col.encode_ncb_u64_optstr_bool, col.decode_ncb_u64_optstr_bool, "", "雪"),
            (col.encode_ncb_u64_optu32_bool, col.decode_ncb_u64_optu32_bool, 0, 0xFFFFFFFF),
        ):
            with self.subTest(shape=decode.__name__):
                rows = [(4, first, True), (5, None, True), (6, last, False)]
                body = encode(rows)
                self.assertEqual(decode(body), rows)
                # Two one-byte ID deltas put the presence bitset at an unaligned offset.
                start = 8 + 8 + 2
                self.assertEqual(body[start : start + 4], b"\x05\0\0\0")
                for pos in (start, start + 3, -1):
                    bad = bytearray(body)
                    bad[pos] |= 0x80
                    with self.assertRaisesRegex(ValueError, "padding"):
                        decode(bytes(bad))
                with self.assertRaises(ValueError):
                    decode(body[:-2])

    def test_byte_offsets_are_checked_without_decoding_text(self) -> None:
        rows = [(1, b"\xff", True), (2, b"", False), (3, b"xy", True)]
        body = col.encode_ncb_u64_bytes_bool(rows)
        self.assertEqual(col.decode_ncb_u64_bytes_bool(body), rows)
        # Four offsets precede the byte fields and the final flag byte.
        table = len(body) - 4 - 4 * 4
        self.assertEqual(body[table : table + 4], bytes(4))
        for pos in (table - 1, table, table + 4, table + 12, -1):
            bad = bytearray(body)
            bad[pos] = 0xFF
            with self.assertRaises(ValueError):
                col.decode_ncb_u64_bytes_bool(bytes(bad))
        with self.assertRaises(ValueError):
            col.decode_ncb_u64_bytes_bool(body + b"\0")

    def test_dictionary_code_outside_the_table_is_rejected(self) -> None:
        body = bytearray(col.encode_ncb_u64_str_bool([(1, "repeated", True)] * 3))
        self.assertEqual(body[4], col.DESC_U64_DICT_STR_BOOL)
        # The last code precedes the single byte of flags.
        body[-5:-1] = (1).to_bytes(4, "little")
        with self.assertRaisesRegex(ValueError, "dictionary code"):
            col.decode_ncb_u64_str_bool(bytes(body))

    def test_empty_names_and_absent_values(self) -> None:
        for rows in ([], [(1, "", False), (2, "", True)]):
            self.assertEqual(col.decode_ncb_u64_str_bool(col.encode_ncb_u64_str_bool(rows)), rows)
        rows = [(1, None, True), (2, None, False)]
        self.assertEqual(col.decode_ncb_u64_optstr_bool(col.encode_ncb_u64_optstr_bool(rows)), rows)
