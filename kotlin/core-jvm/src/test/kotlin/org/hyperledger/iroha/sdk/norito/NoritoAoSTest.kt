// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.norito

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

class NoritoAoSTest {
    private val id = 0x8007060504030201uL.toLong()
    private val idBytes = byteArrayOf(1, 2, 3, 4, 5, 6, 7, -128)
    private val oneRow = byteArrayOf(1, 1) + idBytes

    private fun <T> checkBody(
        rows: List<T>,
        wire: ByteArray,
        encode: (List<T>) -> ByteArray,
        decode: (ByteArray) -> List<T>,
    ) {
        assertContentEquals(wire, encode(rows))
        assertEquals(rows, decode(wire))
        for (length in wire.indices) {
            assertFailsWith<IllegalArgumentException>("prefix of $length bytes") {
                decode(wire.copyOf(length))
            }
        }
        assertFailsWith<IllegalArgumentException> { decode(wire + 0) }
    }

    @Test
    fun `compact bodies preserve the distinct row layouts`(): Unit = with(NoritoAoS) {
        checkBody(
            listOf(NoritoColumnar.StrBoolRow(id, "é", true)),
            oneRow + byteArrayOf(2, -61, -87, 1),
            ::encodeU64StrBool, ::decodeU64StrBool,
        )
        checkBody(
            listOf(NoritoColumnar.BytesRow(id, ByteArray(128))),
            oneRow + byteArrayOf(-128, 1) + ByteArray(128),
            ::encodeU64Bytes, ::decodeU64Bytes,
        )
        checkBody(
            listOf(NoritoColumnar.BytesBoolRow(id, byteArrayOf(-1), false)),
            oneRow + byteArrayOf(1, -1, 0),
            ::encodeU64BytesBool, ::decodeU64BytesBool,
        )
        checkBody(
            listOf(
                NoritoColumnar.BytesOptionalRow(id, null),
                NoritoColumnar.BytesOptionalRow(id, byteArrayOf()),
            ),
            byteArrayOf(2, 1) + idBytes + 0 + idBytes + byteArrayOf(1, 0),
            ::encodeU64OptionalBytes, ::decodeU64OptionalBytes,
        )
        checkBody(
            listOf(NoritoColumnar.OptionalStringBoolRow(id, "", true)),
            oneRow + byteArrayOf(1, 0, 1),
            ::encodeU64OptionalStringBool, ::decodeU64OptionalStringBool,
        )
        checkBody(
            listOf(NoritoColumnar.OptionalU32BoolRow(id, 0xFFFFFFFFL, true)),
            oneRow + byteArrayOf(1, -1, -1, -1, -1, 1),
            ::encodeU64OptionalU32Bool, ::decodeU64OptionalU32Bool,
        )
        checkBody(
            listOf(
                NoritoColumnar.EnumBoolRow(id, NoritoColumnar.EnumName(""), false),
                NoritoColumnar.EnumBoolRow(id, NoritoColumnar.EnumCode(0x80030201L), true),
            ),
            byteArrayOf(2) + idBytes + byteArrayOf(0, 0, 0) + idBytes + byteArrayOf(1, 1, 2, 3, -128, 1),
            ::encodeU64EnumBool, ::decodeU64EnumBool,
        )
    }

    @Test
    fun `counts include empty and multi-byte cases`(): Unit = with(NoritoAoS) {
        checkBody(emptyList(), byteArrayOf(0), ::encodeU64EnumBool, ::decodeU64EnumBool)
        checkBody(emptyList(), byteArrayOf(0, 1), ::encodeU64Bytes, ::decodeU64Bytes)
        val rows = List(128) { NoritoColumnar.BytesRow(0, byteArrayOf()) }
        val wire = byteArrayOf(-128, 1, 1) + ByteArray(128 * 9)
        assertContentEquals(wire, encodeU64Bytes(rows))
        assertEquals(rows, decodeU64Bytes(wire))
        assertFailsWith<IllegalArgumentException> { decodeU64Bytes(byteArrayOf(0, 2)) }
    }

    @Test
    fun `bounds are checked before narrowing counts or field lengths`(): Unit = with(NoritoAoS) {
        val highBit = ByteArray(9) { -128 } + 1
        for (size in listOf(Varint.encode(Int.MAX_VALUE.toLong()), Varint.encode(1L shl 32), highBit)) {
            assertFailsWith<IllegalArgumentException> { decodeU64Bytes(size + 1) }
            assertFailsWith<IllegalArgumentException> { decodeU64EnumBool(size) }
            assertFailsWith<IllegalArgumentException> { decodeU64Bytes(oneRow + size) }
            assertFailsWith<IllegalArgumentException> { decodeU64StrBool(oneRow + size + 1) }
        }
    }

    @Test
    fun `all string fields reject malformed UTF-8`(): Unit = with(NoritoAoS) {
        val invalid = byteArrayOf(1, -61, 0) // Incomplete two-byte character followed by a flag.
        assertFailsWith<IllegalArgumentException> { decodeU64StrBool(oneRow + invalid) }
        assertFailsWith<IllegalArgumentException> { decodeU64OptionalStringBool(oneRow + 1 + invalid) }
        assertFailsWith<IllegalArgumentException> { decodeU64EnumBool(byteArrayOf(1) + idBytes + 0 + invalid) }
    }

    @Test
    fun `only flags accept arbitrary nonzero bytes`(): Unit = with(NoritoAoS) {
        assertTrue(decodeU64StrBool(oneRow + byteArrayOf(0, -1)).single().flag)
        // Supply a complete value so only the tag is invalid.
        assertFailsWith<IllegalArgumentException> { decodeU64OptionalBytes(oneRow + byteArrayOf(2, 0)) }
        assertFailsWith<IllegalArgumentException> { decodeU64OptionalStringBool(oneRow + byteArrayOf(2, 0, 1)) }
        assertFailsWith<IllegalArgumentException> {
            decodeU64EnumBool(byteArrayOf(1) + idBytes + byteArrayOf(2, 3, 0, 0, 0, 1))
        }
    }
}
