package org.hyperledger.iroha.sdk.norito

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class NoritoColumnarTest {
    @Test
    fun adaptiveDecodersRequireAKnownLayout() {
        val decoders = listOf(
            NoritoColumnar::decodeRowsU64StrBoolAdaptive,
            NoritoColumnar::decodeRowsU64BytesAdaptive,
            NoritoColumnar::decodeRowsU64BytesBoolAdaptive,
            NoritoColumnar::decodeRowsU64OptionalStringBoolAdaptive,
            NoritoColumnar::decodeRowsU64OptionalU32BoolAdaptive,
            NoritoColumnar::decodeRowsU64EnumBoolAdaptive,
        )
        for (decode in decoders) {
            assertFailsWith<IllegalArgumentException> { decode(byteArrayOf()) }
            assertFailsWith<IllegalArgumentException> { decode(byteArrayOf(-1, 1)) }
        }
    }

    @Test
    fun `unsigned ID deltas cross the signed boundary but never wrap`() {
        fun rows(first: Long, second: Long) = listOf(
            NoritoColumnar.StrBoolRow(first, "x", true),
            NoritoColumnar.StrBoolRow(second, "y", false),
        )

        for (pair in listOf(
            rows(0L, -1L), rows(-1L, 0L), // gaps too large for i64
            rows(0L, 1L shl 62), // a single ten-byte delta would cost more than a fixed ID
            rows(0L, 1L shl 48), // eight-byte delta ties the fixed width
        )) {
            val data = NoritoColumnar.encodeNcbU64StrBool(pair)
            assertEquals(0x13, data[4].toInt())
            assertEquals(pair, NoritoColumnar.decodeNcbU64StrBool(data))
        }
        for (pair in listOf(rows(Long.MAX_VALUE, Long.MIN_VALUE), rows(Long.MIN_VALUE, Long.MAX_VALUE))) {
            val data = NoritoColumnar.encodeNcbU64StrBool(pair)
            assertEquals(0x53, data[4].toInt())
            assertEquals(pair, NoritoColumnar.decodeNcbU64StrBool(data))
        }
        for (pair in listOf(rows(0L, 1L), rows(-1L, -2L))) {
            val data = NoritoColumnar.encodeNcbU64StrBool(pair)
            data[16] = if (pair.first().id == 0L) 1 else 2 // subtract from zero or add to u64::MAX
            assertFailsWith<IllegalArgumentException> { NoritoColumnar.decodeNcbU64StrBool(data) }
        }
    }

    @Test
    fun `ten byte ZigZag deltas preserve the full signed range when the column saves space`() {
        assertFailsWith<IllegalArgumentException> { Varint.encode(-1L) }
        for ((first, next, encoded) in listOf(
            Triple(0L, 1L shl 62, "80".repeat(9) + "01"),
            Triple(0L, Long.MAX_VALUE, "fe" + "ff".repeat(8) + "01"),
            Triple(Long.MIN_VALUE, 0L, "ff".repeat(9) + "01"),
        )) {
            val rows = listOf(
                NoritoColumnar.StrBoolRow(first, "x", true),
                NoritoColumnar.StrBoolRow(next, "y", false),
                NoritoColumnar.StrBoolRow(next, "z", true),
            )
            val data = NoritoColumnar.encodeNcbU64StrBool(rows)
            assertEquals(0x53, data[4].toInt())
            assertEquals(encoded + "00", data.copyOfRange(16, 27).toHex())
            assertEquals(rows, NoritoColumnar.decodeNcbU64StrBool(data))
            for (last in listOf(0, 2, 0x81)) {
                val bad = data.copyOf().also { it[25] = last.toByte() }
                assertFailsWith<IllegalArgumentException> { NoritoColumnar.decodeNcbU64StrBool(bad) }
            }
        }
    }

    @Test
    fun `ID count must fit fixed values or the delta base and gaps`() {
        for ((descriptor, size) in listOf(0x13 to 15, 0x53 to 8)) {
            val body = byteArrayOf(2, 0, 0, 0, descriptor.toByte(), 0, 0, 0) + ByteArray(size)
            val failure = assertFailsWith<IllegalArgumentException> {
                NoritoColumnar.decodeNcbU64StrBool(body)
            }
            assertEquals("Invalid NCB string row count", failure.message)
        }
    }

    @Test
    fun `enum deltas span the full unsigned code range in either direction`() {
        val rows = listOf(0L, 0xffff_ffffL, 0xffff_ffffL, 0L).mapIndexed { i, code ->
            NoritoColumnar.EnumBoolRow(i.toLong(), NoritoColumnar.EnumCode(code), false)
        }
        val data = NoritoColumnar.encodeNcbU64EnumBool(rows)
        assertEquals(0x67, data[4].toInt())
        // Base code, positive gap, repeated code, negative gap and flags.
        assertEquals("00000000feffffff1f00fdffffff1f00", data.takeLast(16).toByteArray().toHex())
        assertEquals(rows, NoritoColumnar.decodeNcbU64EnumBool(data))
    }

    @Test
    fun `enum code deltas reject both ends of unsigned overflow`() {
        for (base in listOf(0L, 0xffff_ffffL)) {
            val rows = listOf(
                NoritoColumnar.EnumBoolRow(1L, NoritoColumnar.EnumCode(base), false),
                NoritoColumnar.EnumBoolRow(2L, NoritoColumnar.EnumCode(base xor 1L), true),
            )
            val data = NoritoColumnar.encodeNcbU64EnumBool(rows)
            assertEquals(0x67, data[4].toInt())
            assertEquals(rows, NoritoColumnar.decodeNcbU64EnumBool(data))
            data[data.lastIndex - 1] = if (base == 0L) 1 else 2
            assertFailsWith<IllegalArgumentException> { NoritoColumnar.decodeNcbU64EnumBool(data) }
        }
    }

    @Test
    fun `dictionary thresholds preserve first-seen order and enum layout choices`() {
        val names = listOf("zzzzzzzz", "aaaaaaaa", "zzzzzzzz", "zzzzzzzz", "aaaaaaaa")
        val strings = names.mapIndexed { i, name -> NoritoColumnar.StrBoolRow(i.toLong(), name, i == 1) }
        val data = NoritoColumnar.encodeNcbU64StrBool(strings)
        assertEquals(0x93, data[4].toInt() and 0xff)
        assertEquals(
            "020000000000000008000000100000007a7a7a7a7a7a7a7a6161616161616161" +
                "000000000100000000000000000000000100000002",
            data.copyOfRange(48, data.size).toHex(),
        )
        assertEquals(strings, NoritoColumnar.decodeNcbU64StrBool(data))
        assertEquals(0x53, NoritoColumnar.encodeNcbU64StrBool(strings.take(4))[4].toInt())
        val short = strings.map { NoritoColumnar.StrBoolRow(it.id, "雪雪雪", it.flag) }
        assertEquals(0x53, NoritoColumnar.encodeNcbU64StrBool(short)[4].toInt())

        val enums = listOf(NoritoColumnar.EnumBoolRow(0L, NoritoColumnar.EnumCode(7L), true)) +
            strings.map { NoritoColumnar.EnumBoolRow(it.id + 1, NoritoColumnar.EnumName(it.name), it.flag) } +
            NoritoColumnar.EnumBoolRow(6L, NoritoColumnar.EnumCode(6L), false)
        val encoded = NoritoColumnar.encodeNcbU64EnumBool(enums)
        assertEquals(0xe7, encoded[4].toInt() and 0xff)
        assertEquals(enums, NoritoColumnar.decodeNcbU64EnumBool(encoded))
    }

    @Test
    fun `small rows with empty fields keep fixed IDs and duplicate offsets`() {
        val names = listOf("", "x")
        val strings = names.mapIndexed { i, name -> NoritoColumnar.StrBoolRow(i.toLong(), name, true) }
        val bytes = strings.map { NoritoColumnar.BytesBoolRow(it.id, it.name.toByteArray(), it.flag) }
        val raw = bytes.map { NoritoColumnar.BytesRow(it.id, it.data) }
        val ids = "00000000000000000100000000000000"
        val body = ids + "00000000000000000100000078"
        assertEquals("0200000013000000" + body + "03", NoritoColumnar.encodeNcbU64StrBool(strings).toHex())
        assertEquals("0200000014000000" + body + "03", NoritoColumnar.encodeNcbU64BytesBool(bytes).toHex())
        assertEquals("0200000021000000" + body, NoritoColumnar.encodeNcbU64Bytes(raw).toHex())
    }

    @Test
    fun `optional bitmaps span bytes and distinguish empty from absent fields`() {
        val rows = List(9) { i ->
            val name = when (i) {
                0 -> ""
                7 -> "猫"
                8 -> "x"
                else -> null
            }
            NoritoColumnar.OptionalStringBoolRow(i + 1L, name, i == 1 || i >= 7)
        }
        val encoded = NoritoColumnar.encodeNcbU64OptionalStringBool(rows)
        assertEquals(
            "8101000000000000000000000300000004000000e78cab788201",
            encoded.copyOfRange(24, encoded.size).toHex(),
        )
        assertEquals(rows, NoritoColumnar.decodeNcbU64OptionalStringBool(encoded))
        val bytes = rows.map { NoritoColumnar.BytesOptionalRow(it.id, it.value?.toByteArray()) }
        val encodedBytes = NoritoColumnar.encodeNcbU64OptionalBytes(bytes)
        assertEquals("8101", encodedBytes.takeLast(2).toByteArray().toHex())
        assertEquals(bytes, NoritoColumnar.decodeNcbU64OptionalBytes(encodedBytes))
    }

    @Test
    fun `adaptive selection keeps AoS on ties and above the small row limit`() {
        val tie = listOf("a".repeat(128), "b".repeat(129), "c".repeat(130), "d").mapIndexed { i, name ->
            NoritoColumnar.StrBoolRow(i * 64L, name, false)
        }
        assertEquals(NoritoAoS.encodeU64StrBool(tie).size, NoritoColumnar.encodeNcbU64StrBool(tie).size)
        assertEquals(0, NoritoColumnar.encodeRowsU64StrBoolAdaptive(tie)[0].toInt())
        val rows = List(65) { NoritoColumnar.StrBoolRow(it.toLong(), "x", false) }
        assertEquals(1, NoritoColumnar.encodeRowsU64StrBoolAdaptive(rows.take(64))[0].toInt())
        assertEquals(0, NoritoColumnar.encodeRowsU64StrBoolAdaptive(rows)[0].toInt())
    }

    @Test
    fun `plain names require ordered UTF-8 boundaries and exact flags`() {
        val rows = listOf(
            NoritoColumnar.StrBoolRow(1L, "é", true),
            NoritoColumnar.StrBoolRow(2L, "", false),
            NoritoColumnar.StrBoolRow(3L, "x", true),
        )
        // Delta IDs, two padding bytes, offsets [0, 2, 2, 3], UTF-8 and flags.
        val data = ("0300000053000000010000000000000002020000" +
            "00000000020000000200000003000000c3a97805").hexToByteArray()
        assertEquals(rows, NoritoColumnar.decodeNcbU64StrBool(data))
        for ((index, value) in listOf(
            5 to 1, 18 to 1, // ID and name alignment
            20 to 2, 24 to 1, 24 to 3, // non-zero start, split character, decreasing offset
            36 to 0xff, data.lastIndex to 8, // invalid UTF-8 and unused flag bit
        )) {
            assertFailsWith<IllegalArgumentException>("byte $index set to $value") {
                NoritoColumnar.decodeNcbU64StrBool(data.copyOf().also { it[index] = value.toByte() })
            }
        }
        assertFailsWith<IllegalArgumentException> { NoritoColumnar.decodeNcbU64StrBool(data.withTrailing()) }
        assertFailsWith<IllegalArgumentException> { NoritoColumnar.decodeNcbU64StrBool(data.copyOf(data.lastIndex)) }
    }

    @Test
    fun `string and enum dictionaries validate UTF-8 before resolving codes`() {
        val strings = "020000009300000001000000000000000200000000000000".hexToByteArray()
        val enums = "02000000e10000000100000000000000020000000000000000000000".hexToByteArray()
        // Two entries ["é", "x"], one byte of padding, codes [1, 0], flags.
        val dictionary = "02000000000000000200000003000000c3a97800010000000000000001".hexToByteArray()
        assertEquals(
            listOf(NoritoColumnar.StrBoolRow(1L, "x", true), NoritoColumnar.StrBoolRow(2L, "é", false)),
            NoritoColumnar.decodeNcbU64StrBool(strings + dictionary),
        )
        assertEquals(
            listOf(
                NoritoColumnar.EnumBoolRow(1L, NoritoColumnar.EnumName("x"), true),
                NoritoColumnar.EnumBoolRow(2L, NoritoColumnar.EnumName("é"), false),
            ),
            NoritoColumnar.decodeNcbU64EnumBool(enums + dictionary),
        )
        for ((index, value) in listOf(
            0 to 20, 4 to 2, 8 to 1, // truncated table, non-zero start, split character
            19 to 1, 20 to 2, // non-zero padding, out-of-range dictionary code
        )) {
            val malformed = dictionary.copyOf().also { it[index] = value.toByte() }
            assertFailsWith<IllegalArgumentException>("string dictionary byte $index") {
                NoritoColumnar.decodeNcbU64StrBool(strings + malformed)
            }
            assertFailsWith<IllegalArgumentException>("enum dictionary byte $index") {
                NoritoColumnar.decodeNcbU64EnumBool(enums + malformed)
            }
        }
    }

    @Test
    fun `enum codes require zero alignment padding even when empty`() {
        val name = NoritoColumnar.EnumBoolRow(1L, NoritoColumnar.EnumName("é"), true)
        val code = NoritoColumnar.EnumBoolRow(2L, NoritoColumnar.EnumCode(42L), false)
        for (rows in listOf(listOf(name), listOf(name, code))) {
            val data = NoritoColumnar.encodeNcbU64EnumBool(rows)
            assertEquals(rows, NoritoColumnar.decodeNcbU64EnumBool(data))
            val codeBytes = (rows.size - 1) * 4
            data[data.lastIndex - codeBytes - 1] = 1
            assertFailsWith<IllegalArgumentException> { NoritoColumnar.decodeNcbU64EnumBool(data) }
        }
    }

    @Test
    fun `optional string columnar matches Rust golden and rejects malformed payloads`() {
        val rows = listOf(
            NoritoColumnar.OptionalStringBoolRow(1L, "a", false),
            NoritoColumnar.OptionalStringBoolRow(2L, null, true),
            NoritoColumnar.OptionalStringBoolRow(3L, "bc", false),
        )

        val columnar = NoritoColumnar.encodeNcbU64OptionalStringBool(rows)
        assertEquals(
            "030000005b000000010000000000000002020500000000000000010000000300000061626302",
            columnar.toHex(),
        )
        assertEquals(rows, NoritoColumnar.decodeNcbU64OptionalStringBool(columnar))
        assertEquals(
            rows,
            NoritoColumnar.decodeRowsU64OptionalStringBoolAdaptive(
                NoritoColumnar.encodeRowsU64OptionalStringBoolAdaptive(rows),
            ),
        )
        assertEquals(rows, NoritoAoS.decodeU64OptionalStringBool(NoritoAoS.encodeU64OptionalStringBool(rows)))

        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.decodeNcbU64OptionalStringBool(columnar.withTrailing())
        }
        val badPresence = columnar.copyOf()
        badPresence[18] = (badPresence[18].toInt() or 0x08).toByte()
        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.decodeNcbU64OptionalStringBool(badPresence)
        }
        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.decodeNcbU64OptionalStringBool(columnar.copyOf().also { it[21] = 1 })
        }
        val badUtf8 = columnar.copyOf()
        badUtf8[34] = 0xFF.toByte()
        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.decodeNcbU64OptionalStringBool(badUtf8)
        }
    }

    @Test
    fun `optional u32 columnar matches Rust golden and rejects malformed payloads`() {
        val rows = listOf(
            NoritoColumnar.OptionalU32BoolRow(1L, 7L, false),
            NoritoColumnar.OptionalU32BoolRow(2L, null, true),
            NoritoColumnar.OptionalU32BoolRow(3L, 9L, false),
        )

        val columnar = NoritoColumnar.encodeNcbU64OptionalU32Bool(rows)
        assertEquals(
            "030000005c0000000100000000000000020205000000070000000900000002",
            columnar.toHex(),
        )
        assertEquals(rows, NoritoColumnar.decodeNcbU64OptionalU32Bool(columnar))
        assertEquals(
            rows,
            NoritoColumnar.decodeRowsU64OptionalU32BoolAdaptive(
                NoritoColumnar.encodeRowsU64OptionalU32BoolAdaptive(rows),
            ),
        )
        assertEquals(rows, NoritoAoS.decodeU64OptionalU32Bool(NoritoAoS.encodeU64OptionalU32Bool(rows)))

        // Check unused presence bits, local padding after the bitmap, and unused flag bits.
        for ((index, value) in listOf(18 to 0x0d, 21 to 1, columnar.lastIndex to 0x0a)) {
            assertFailsWith<IllegalArgumentException>("optional u32 byte $index") {
                NoritoColumnar.decodeNcbU64OptionalU32Bool(columnar.copyOf().also { it[index] = value.toByte() })
            }
        }
        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.decodeNcbU64OptionalU32Bool(columnar.withTrailing())
        }

        val badAos = NoritoAoS.encodeU64OptionalU32Bool(rows)
        badAos[10] = 2
        assertFailsWith<IllegalArgumentException> {
            NoritoAoS.decodeU64OptionalU32Bool(badAos)
        }
        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.OptionalU32BoolRow(1L, 0x1_0000_0000L, false)
        }
    }

    @Test
    fun `bytes bool columnar and adaptive layouts match Rust goldens`() {
        val rows = listOf(
            NoritoColumnar.BytesBoolRow(1L, byteArrayOf(0x61, 0x62, 0x63), true),
            NoritoColumnar.BytesBoolRow(2L, byteArrayOf(0x00, 0xFF.toByte()), false),
        )

        val columnar = NoritoColumnar.encodeNcbU64BytesBool(rows)
        assertEquals(
            "020000005400000001000000000000000200000000000000030000000500000061626300ff01",
            columnar.toHex(),
        )
        val source = columnar.copyOf()
        val decoded = NoritoColumnar.decodeNcbU64BytesBool(source)
        source.fill(0)
        assertEquals(rows, decoded)

        val adaptive = NoritoColumnar.encodeRowsU64BytesBoolAdaptive(rows)
        assertEquals("0002010100000000000000036162630102000000000000000200ff00", adaptive.toHex())
        assertEquals(rows, NoritoColumnar.decodeRowsU64BytesBoolAdaptive(adaptive))
        assertEquals(rows, NoritoAoS.decodeU64BytesBool(NoritoAoS.encodeU64BytesBool(rows)))

        // Delta IDs end at byte 17. The offset table starts at byte 20.
        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.decodeNcbU64BytesBool(columnar.copyOf().also { it[19] = 1 })
        }
        val badFlags = columnar.copyOf()
        badFlags[badFlags.size - 1] = (badFlags.last().toInt() or 0x04).toByte()
        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.decodeNcbU64BytesBool(badFlags)
        }
        assertFailsWith<IllegalArgumentException> {
            NoritoColumnar.decodeNcbU64BytesBool(columnar.copyOf(columnar.size - 1))
        }
    }

    @Test
    fun `optional offsets distinguish null and empty fields after buffer growth`() {
        val fields = listOf(null, "", "雪💫", null)
        val strings = fields.mapIndexed { i, text ->
            NoritoColumnar.OptionalStringBoolRow(i + 1L, text, i % 2 == 0)
        }
        val bytes = fields.mapIndexed { i, text ->
            NoritoColumnar.BytesOptionalRow(i + 1L, text?.encodeToByteArray())
        }
        // Optional strings have one offset per present row after the leading zero.
        val names = NoritoColumnar.encodeNcbU64OptionalStringBool(strings)
        assertEquals(
            "040000005b000000010000000000000002020206000000" +
                "000000000000000007000000e99baaf09f92ab05",
            names.toHex(),
        )
        assertEquals(strings, NoritoColumnar.decodeNcbU64OptionalStringBool(names))
        // Optional bytes keep an offset per row, including absent entries.
        val binary = NoritoColumnar.encodeNcbU64OptionalBytes(bytes)
        assertEquals(
            "04000000710000000100000000000000020000000000000003000000000000000400000000000000" +
                "0000000000000000000000000700000007000000e99baaf09f92ab06",
            binary.toHex(),
        )
        assertEquals(bytes, NoritoColumnar.decodeNcbU64OptionalBytes(binary))
    }

    @Test
    fun `mixed enum columns retain row order across the JVM adaptive threshold`() {
        for (count in listOf(63, 64, 65, 257)) {
            val rows = java.util.LinkedList<NoritoColumnar.EnumBoolRow>()
            repeat(count) { i ->
                val value = if (i % 3 == 0) {
                    NoritoColumnar.EnumName("${i}雪💫")
                } else {
                    NoritoColumnar.EnumCode(i.toLong())
                }
                rows.add(NoritoColumnar.EnumBoolRow(i.toLong(), value, i % 5 == 0))
            }
            val raw = NoritoColumnar.encodeNcbU64EnumBool(rows)
            assertEquals(0x67, raw[4].toInt())
            assertEquals(rows, NoritoColumnar.decodeNcbU64EnumBool(raw))
            val adaptive = NoritoColumnar.encodeRowsU64EnumBoolAdaptive(rows)
            assertEquals(if (count <= 64) 1 else 0, adaptive[0].toInt())
            assertEquals(rows, NoritoColumnar.decodeRowsU64EnumBoolAdaptive(adaptive))
        }
    }

    @Test
    fun `fixed byte columns require exact framing and checked offsets`() {
        // One ID, offsets [0, 2], two bytes and (for optional bytes only) a presence bit.
        val bytes = "010000002100000001000000000000000000000002000000cafe".hexToByteArray()
        val optional = bytes.copyOf().also { it[4] = 0x71 } + 1.toByte()
        val payload = "cafe".hexToByteArray()
        assertEquals(listOf(NoritoColumnar.BytesRow(1, payload)), NoritoColumnar.decodeNcbU64Bytes(bytes))
        assertEquals(
            listOf(NoritoColumnar.BytesOptionalRow(1, payload)),
            NoritoColumnar.decodeNcbU64OptionalBytes(optional),
        )
        for ((data, decode) in listOf(
            bytes to NoritoColumnar::decodeNcbU64Bytes,
            optional to NoritoColumnar::decodeNcbU64OptionalBytes,
        )) {
            for (length in data.indices) {
                assertFailsWith<IllegalArgumentException>("truncated at $length") { decode(data.copyOf(length)) }
            }
            assertFailsWith<IllegalArgumentException> { decode(data.withTrailing()) }
            for ((index, value) in listOf(
                3 to 0x7f, 4 to 0, 5 to 1, // oversized row count, descriptor, alignment
                16 to 1, 19 to 0x80, 20 to 4, 23 to 0x80, // nonzero start, negative or out-of-bounds offsets
            )) {
                assertFailsWith<IllegalArgumentException>("byte $index") {
                    decode(data.copyOf().also { it[index] = value.toByte() })
                }
            }
        }
        for (flags in listOf(0, 3)) { // absent with data, unused presence bit
            assertFailsWith<IllegalArgumentException> {
                NoritoColumnar.decodeNcbU64OptionalBytes(optional.copyOf().also { it[it.lastIndex] = flags.toByte() })
            }
        }
    }

    @Test
    fun `enum descriptor allows only the three independent encoding options`() {
        // Empty columns are valid with every option and still require the offset sentinel.
        for (descriptor in 0..255) {
            val dictionary = descriptor and 0x80 != 0
            val data = ByteArray(if (dictionary) 16 else 12).also { it[4] = descriptor.toByte() }
            if (descriptor in listOf(0x61, 0x63, 0x65, 0x67, 0xe1, 0xe3, 0xe5, 0xe7)) {
                assertEquals(emptyList(), NoritoColumnar.decodeNcbU64EnumBool(data))
            } else {
                assertFailsWith<IllegalArgumentException>("descriptor $descriptor") {
                    NoritoColumnar.decodeNcbU64EnumBool(data)
                }
            }
        }
    }

    private fun ByteArray.withTrailing(): ByteArray = copyOf(size + 1).also { it[it.size - 1] = 0x55 }

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it.toInt() and 0xFF) }
}
