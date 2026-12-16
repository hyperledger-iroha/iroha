# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Wire layouts, encoding choices, and validation for NCB columns."""

import unittest
from itertools import product

from norito import aos
from norito import columnar as col


class ColumnarTests(unittest.TestCase):
    def test_enum_writers_accept_each_value_form_and_single_pass_rows(self) -> None:
        values = ("雪", 3, ("name", 42), ("code", "7"), col.EnumName("z"), col.EnumCode(0))
        canonical = ("雪", 3, "42", 7, "z", 0)
        for count in (0, 1, 64, 65):
            with self.subTest(count=count):
                rows = [(i, values[i % len(values)], i % 2 == 0) for i in range(count)]
                plain = [(i, canonical[i % len(canonical)], flag) for i, _, flag in rows]
                body = col.encode_ncb_u64_enum_bool(plain)
                self.assertEqual(col.encode_ncb_u64_enum_bool(iter(rows)), body)
                adaptive = col.encode_rows_u64_enum_bool_adaptive(iter(rows))
                self.assertEqual(adaptive, col.encode_rows_u64_enum_bool_adaptive(plain))
                if count == 1:
                    self.assertEqual(adaptive[0], col.ADAPTIVE_TAG_AOS)
                if count > 64:
                    self.assertEqual(adaptive, b"\x01" + body)

    def test_dictionary_cutoff_counts_only_names_and_unicode_characters(self) -> None:
        for names, expected in (
            (["雪" * 8] * 2 + ["月" * 8] * 3, True),  # Exactly two distinct names in five.
            (["雪" * 7] * 5, False),  # Seven characters despite 21 UTF-8 bytes.
            (["雪" * 20, "月" * 20] + ["日" * 20] * 3, False),
        ):
            with self.subTest(names=names):
                rows = [(i, name, False) for i, name in enumerate(names)]
                mixed = rows + [(10 + i, i, True) for i in range(5)]
                self.assertEqual(bool(col.encode_ncb_u64_str_bool(rows)[4] & 0x80), expected)
                self.assertEqual(bool(col.encode_ncb_u64_enum_bool(mixed)[4] & 0x80), expected)
                forced = col.encode_ncb_u64_enum_bool(mixed, use_name_dict=True)
                self.assertTrue(forced[4] & 0x80)

        # A third distinct name rules out a dictionary, but later names are still checked.
        rows = [(i, str(i), False) for i in range(4)]
        for malformed in (None, []):
            with self.assertRaises(TypeError):
                col.encode_ncb_u64_str_bool([*rows, (4, malformed, True)])

    def test_enum_writers_reject_bad_markers_and_integer_overflow(self) -> None:
        for encode in (col.encode_ncb_u64_enum_bool, col.encode_rows_u64_enum_bool_adaptive):
            with self.subTest(encoder=encode.__name__):
                with self.assertRaises(TypeError):
                    encode([(0, ("unknown", 1), False)])
                for row in ((0, -1, True), (0, 1 << 32, True), (-1, 1, True), (1 << 64, 1, True)):
                    with self.assertRaises(OverflowError):
                        encode([(0, 0, True), row])

    def test_decoders_consume_one_complete_block(self) -> None:
        for shape, values in (
            ("str", ("雪", "")),
            ("bytes", (b"", b"\xff")),
            ("optstr", (None, "雪")),
            ("optu32", (0xFFFFFFFF, None)),
            ("enum", (col.EnumName("雪"), col.EnumCode(0))),
        ):
            encode = getattr(col, f"encode_ncb_u64_{shape}_bool")
            decode = getattr(col, f"decode_ncb_u64_{shape}_bool")
            self.assertEqual(decode(encode([])), [])
            # Nine rows cross a bitmap boundary. Wide gaps force fixed-width IDs.
            for gap in (1, 2**64 - 1):
                with self.subTest(shape=shape, gap=gap):
                    rows = [((i % 2) * gap, values[i % 2], i % 3 != 0) for i in range(9)]
                    body = encode(rows)
                    self.assertEqual(decode(body), rows)
                    for end in range(len(body)):
                        with self.assertRaises(ValueError, msg=f"truncated at {end}"):
                            decode(body[:end])
                    with self.assertRaises(ValueError):
                        decode(body + b"\0")
                    with self.assertRaisesRegex(ValueError, "descriptor"):
                        decode(body[:4] + b"\xff" + body[5:])
                    with self.assertRaisesRegex(ValueError, "IDs"):
                        decode(b"\xff" * 4 + body[4:])

    def test_enum_descriptor_bits_select_independent_columns(self) -> None:
        rows = [
            (7, col.EnumName(""), False),
            (6, col.EnumCode(0xFFFFFFFF), True),
            (6, col.EnumName("雪"), True),
            (9, col.EnumCode(0), False),
            (5, col.EnumName(""), True),
        ]
        for ids, names, codes in product((False, True), repeat=3):
            with self.subTest(id_delta=ids, dictionary=names, code_delta=codes):
                body = col.encode_ncb_u64_enum_bool(
                    rows, use_delta_ids=ids, use_name_dict=names, use_code_delta=codes
                )
                self.assertEqual(body[4], 0x61 | (ids << 1) | (codes << 2) | (names << 7))
                self.assertEqual(col.decode_ncb_u64_enum_bool(body), rows)

        # Replace a code tag without changing either dense column's length.
        bad = bytearray(col.encode_ncb_u64_enum_bool(rows, use_delta_ids=False))
        bad[8 + 8 * len(rows) + 1] = 2
        with self.assertRaisesRegex(ValueError, "invalid enum tag"):
            col.decode_ncb_u64_enum_bool(bytes(bad))

    def test_adaptive_decoders_require_a_known_layout(self) -> None:
        for decode in (
            col.decode_rows_u64_str_bool_adaptive,
            col.decode_rows_u64_bytes_bool_adaptive,
            col.decode_rows_u64_optstr_bool_adaptive,
            col.decode_rows_u64_optu32_bool_adaptive,
            col.decode_rows_u64_enum_bool_adaptive,
        ):
            for payload in (b"", b"\xff\x01"):
                with (
                    self.subTest(decode=decode.__name__, payload=payload),
                    self.assertRaisesRegex(ValueError, "adaptive"),
                ):
                    decode(payload)

    def test_optional_columns_share_id_presence_and_flag_bytes(self) -> None:
        # ID deltas -2 and 0. Presence bits are padded relative to the column start.
        ids_and_presence = bytes.fromhex("0900000000000000 0300 05000000")
        for encode, desc, values, fields in (
            (col.encode_ncb_u64_optstr_bool, 0x5B, ("雪", ""), "000000000300000003000000e99baa"),
            (col.encode_ncb_u64_optu32_bool, 0x5C, (3, 0), "03000000 00000000"),
        ):
            with self.subTest(descriptor=desc):
                rows = [(9, values[0], True), (7, None, False), (7, values[1], True)]
                header = bytes([3, 0, 0, 0, desc, 0, 0, 0])
                expected = header + ids_and_presence + bytes.fromhex(fields) + b"\x05"
                self.assertEqual(encode(rows), expected)

    def test_enum_dictionary_preserves_first_occurrence_and_utf8_byte_lengths(self) -> None:
        rows = [(10, "z", True), (11, 7, False), (9, "雪", True), (9, 6, True), (10, "z", False)]
        body = col.encode_ncb_u64_enum_bool(
            rows, use_delta_ids=True, use_name_dict=True, use_code_delta=True
        )
        expected = bytes.fromhex(
            "05000000 e7000000 0a00000000000000 02030002 "  # header and IDs
            "0001000100 000000 "  # tags and padding
            "02000000 00000000 01000000 04000000 7ae99baa "  # dictionary
            "00000000 01000000 00000000 07000000 01 0d"  # name indexes, codes, flags
        )
        self.assertEqual(body, expected)

    def test_id_delta_requires_a_strict_size_saving_and_respects_empty_fields(self) -> None:
        for encode, empty, field, fixed, delta in (
            (col.encode_ncb_u64_str_bool, "", "x", 0x13, 0x53),
            (col.encode_ncb_u64_bytes_bool, b"", b"x", 0x14, 0x54),
        ):
            with self.subTest(encoder=encode.__name__):
                rows = [(0, empty, True), (1, field, True)]
                self.assertEqual(encode(rows)[4], fixed)
                self.assertEqual(encode(rows + [(2, field, False)])[4], delta)
                # Zigzag first needs eight bytes at a positive gap of 2**48.
                for gap, desc in [((1 << 48) - 1, delta), (1 << 48, fixed)]:
                    self.assertEqual(encode([(0, field, True), (gap, field, False)])[4], desc)

    def test_adaptive_ties_use_aos_and_large_blocks_skip_the_comparison(self) -> None:
        rows = [(0, 5, True), (1, 5, True)]
        aos_body = aos.encode_rows_u64_optu32_bool(rows)
        self.assertEqual(len(aos_body), len(col.encode_ncb_u64_optu32_bool(rows)))
        self.assertEqual(col.encode_rows_u64_optu32_bool_adaptive(rows), b"\0" + aos_body)

        # Wide ID gaps make AoS shorter on both sides of the row threshold.
        rows = [((i % 2) * (2**64 - 1), "x", True) for i in range(65)]
        self.assertEqual(col.encode_rows_u64_str_bool_adaptive(rows[:64])[0], 0)
        self.assertEqual(col.encode_rows_u64_str_bool_adaptive(rows)[0], 1)

    def test_forced_id_delta_still_requires_a_signed_64_bit_gap(self) -> None:
        for first, second, delta in (
            (0, 2**63 - 1, True),
            (2**63, 0, True),
            (0, 2**63, False),
            (0, 2**64 - 1, False),
            (2**64 - 1, 0, False),
        ):
            with self.subTest(first=first, second=second):
                rows = [(first, col.EnumName("a"), True), (second, col.EnumCode(2), False)]
                body = col.encode_ncb_u64_enum_bool(rows, use_delta_ids=True)
                self.assertEqual(bool(body[4] & 0x02), delta)
                self.assertEqual(col.decode_ncb_u64_enum_bool(body), rows)

    def test_id_and_code_delta_cannot_wrap(self) -> None:
        for code, width, pos in [(False, 64, 16), (True, 32, -2)]:
            for base, delta in [(0, 1), (2**width - 1, 2)]:
                with self.subTest(width=width, base=base):
                    rows = [(0, base, True) if code else (base, 0, True)] * 2
                    body = col.encode_ncb_u64_enum_bool(
                        rows, use_delta_ids=not code, use_code_delta=code
                    )
                    bad = bytearray(body)
                    bad[pos] = delta  # Zigzag -1 at zero or +1 at the maximum.
                    with self.assertRaisesRegex(ValueError, "delta out of range"):
                        col.decode_ncb_u64_enum_bool(bytes(bad))

    def test_id_deltas_require_canonical_varints(self) -> None:
        body = col.encode_ncb_u64_optu32_bool([(0, None, True), (0, None, False)])
        for delta in (b"\x80\x00", b"\x80" * 9 + b"\x00", b"\x80" * 9 + b"\x02"):
            with self.subTest(delta=delta), self.assertRaisesRegex(ValueError, "varint"):
                col.decode_ncb_u64_optu32_bool(body[:16] + delta + body[17:])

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

    def test_invalid_text_is_rejected_before_later_columns(self) -> None:
        rows = [(1, "雪", True), (2, "unused", False)]
        for dictionary in (False, True):
            with self.subTest(dictionary=dictionary):
                body = bytearray(col.encode_ncb_u64_enum_bool(rows, use_name_dict=dictionary))
                if dictionary:
                    # Point both codes at the first entry. The second still requires valid UTF-8.
                    body[-5:-1] = bytes(4)
                body[body.index(b"unused")] = 0xFF
                with self.assertRaises(UnicodeDecodeError):
                    col.decode_ncb_u64_enum_bool(bytes(body[:-1]))  # Flag byte also missing.

    def test_empty_names_and_absent_values(self) -> None:
        for rows in ([], [(1, "", False), (2, "", True)]):
            self.assertEqual(col.decode_ncb_u64_str_bool(col.encode_ncb_u64_str_bool(rows)), rows)
        rows = [(1, None, True), (2, None, False)]
        self.assertEqual(col.decode_ncb_u64_optstr_bool(col.encode_ncb_u64_optstr_bool(rows)), rows)
