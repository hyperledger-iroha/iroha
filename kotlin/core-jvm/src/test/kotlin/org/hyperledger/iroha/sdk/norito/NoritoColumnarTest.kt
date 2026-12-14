package org.hyperledger.iroha.sdk.norito

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class NoritoColumnarTest {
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

    private fun ByteArray.withTrailing(): ByteArray = copyOf(size + 1).also { it[it.size - 1] = 0x55 }

    private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it.toInt() and 0xFF) }
}
