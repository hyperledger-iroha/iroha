// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.norito

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CharacterCodingException

private const val VERSION = 0x1

/** Compact array-of-structs bodies. Only enum rows follow the count without a version byte. */
internal object NoritoAoS {

    @JvmStatic
    fun encodeU64StrBool(rows: List<NoritoColumnar.StrBoolRow>): ByteArray =
        encodeRows(rows) { row ->
            writeId(row.id)
            writeField(row.name.encodeToByteArray())
            writeFlag(row.flag)
        }

    @JvmStatic
    fun decodeU64StrBool(body: ByteArray): List<NoritoColumnar.StrBoolRow> =
        decodeRows(body, minRowBytes = 10) {
            NoritoColumnar.StrBoolRow(readId(), readString(), readFlag())
        }

    @JvmStatic
    fun encodeU64Bytes(rows: List<NoritoColumnar.BytesRow>): ByteArray =
        encodeRows(rows) { row ->
            writeId(row.id)
            writeField(row.dataRaw())
        }

    @JvmStatic
    fun decodeU64Bytes(body: ByteArray): List<NoritoColumnar.BytesRow> =
        decodeRows(body, minRowBytes = 9) {
            NoritoColumnar.BytesRow(readId(), readBytes())
        }

    @JvmStatic
    fun encodeU64OptionalBytes(rows: List<NoritoColumnar.BytesOptionalRow>): ByteArray =
        encodeRows(rows) { row ->
            writeId(row.id)
            writeOptional(row.dataRaw()) { writeField(it) }
        }

    @JvmStatic
    fun decodeU64OptionalBytes(body: ByteArray): List<NoritoColumnar.BytesOptionalRow> =
        decodeRows(body, minRowBytes = 9) {
            NoritoColumnar.BytesOptionalRow(readId(), readOptional { readBytes() })
        }

    @JvmStatic
    fun encodeU64OptionalStringBool(rows: List<NoritoColumnar.OptionalStringBoolRow>): ByteArray =
        encodeRows(rows) { row ->
            writeId(row.id)
            writeOptional(row.value) { writeField(it.encodeToByteArray()) }
            writeFlag(row.flag)
        }

    @JvmStatic
    fun decodeU64OptionalStringBool(body: ByteArray): List<NoritoColumnar.OptionalStringBoolRow> =
        decodeRows(body, minRowBytes = 10) {
            NoritoColumnar.OptionalStringBoolRow(readId(), readOptional { readString() }, readFlag())
        }

    @JvmStatic
    fun encodeU64OptionalU32Bool(rows: List<NoritoColumnar.OptionalU32BoolRow>): ByteArray =
        encodeRows(rows) { row ->
            writeId(row.id)
            writeOptional(row.value) { writeU32(it) }
            writeFlag(row.flag)
        }

    @JvmStatic
    fun decodeU64OptionalU32Bool(body: ByteArray): List<NoritoColumnar.OptionalU32BoolRow> =
        decodeRows(body, minRowBytes = 10) {
            NoritoColumnar.OptionalU32BoolRow(readId(), readOptional { readU32() }, readFlag())
        }

    @JvmStatic
    fun encodeU64BytesBool(rows: List<NoritoColumnar.BytesBoolRow>): ByteArray =
        encodeRows(rows) { row ->
            writeId(row.id)
            writeField(row.dataRaw())
            writeFlag(row.flag)
        }

    @JvmStatic
    fun decodeU64BytesBool(body: ByteArray): List<NoritoColumnar.BytesBoolRow> =
        decodeRows(body, minRowBytes = 10) {
            NoritoColumnar.BytesBoolRow(readId(), readBytes(), readFlag())
        }

    @JvmStatic
    fun encodeU64EnumBool(rows: List<NoritoColumnar.EnumBoolRow>): ByteArray =
        encodeRows(rows, versioned = false) { row ->
            writeId(row.id)
            when (val value = row.value) {
                is NoritoColumnar.EnumName -> {
                    write(0)
                    writeField(value.name.encodeToByteArray())
                }
                is NoritoColumnar.EnumCode -> {
                    write(1)
                    writeU32(value.code)
                }
            }
            writeFlag(row.flag)
        }

    @JvmStatic
    fun decodeU64EnumBool(body: ByteArray): List<NoritoColumnar.EnumBoolRow> =
        decodeRows(body, minRowBytes = 11, versioned = false) {
            val id = readId()
            val value = when (val tag = readByte("enum tag")) {
                0 -> NoritoColumnar.EnumName(readString())
                1 -> NoritoColumnar.EnumCode(readU32())
                else -> throw IllegalArgumentException("Invalid enum tag: $tag")
            }
            NoritoColumnar.EnumBoolRow(id, value, readFlag())
        }

    private fun <T> encodeRows(
        rows: List<T>,
        versioned: Boolean = true,
        writeRow: ByteArrayOutputStream.(T) -> Unit,
    ): ByteArray {
        val out = ByteArrayOutputStream()
        Varint.writeUnsigned(out, rows.size.toLong())
        if (versioned) out.write(VERSION)
        for (row in rows) out.writeRow(row)
        return out.toByteArray()
    }

    private fun ByteArrayOutputStream.writeLe(value: Long, width: Int) {
        for (i in 0 until width) write((value ushr (8 * i)).toInt())
    }

    private fun ByteArrayOutputStream.writeId(id: Long) = writeLe(id, Long.SIZE_BYTES)

    private fun ByteArrayOutputStream.writeU32(value: Long) = writeLe(value, Int.SIZE_BYTES)

    private fun ByteArrayOutputStream.writeField(bytes: ByteArray) {
        Varint.writeUnsigned(this, bytes.size.toLong())
        write(bytes, 0, bytes.size)
    }

    private fun ByteArrayOutputStream.writeFlag(value: Boolean) = write(if (value) 1 else 0)

    private inline fun <T : Any> ByteArrayOutputStream.writeOptional(value: T?, emit: (T) -> Unit) {
        writeFlag(value != null)
        if (value != null) emit(value)
    }

    private fun <T> decodeRows(
        body: ByteArray,
        minRowBytes: Int,
        versioned: Boolean = true,
        readRow: ByteBuffer.() -> T,
    ): List<T> {
        val input = ByteBuffer.wrap(body).order(ByteOrder.LITTLE_ENDIAN)
        val count = Varint.decode(input).value
        if (versioned) {
            val version = input.readByte("version")
            require(version == VERSION) { "Unsupported AoS version byte: $version" }
        }
        // Bound the unsigned count before narrowing it or allocating the list.
        require(count >= 0 && count <= input.remaining() / minRowBytes) {
            "AoS row count exceeds payload bounds"
        }
        val rows = List(count.toInt()) { input.readRow() }
        require(!input.hasRemaining()) { "Trailing bytes after AoS decode" }
        return rows
    }

    private fun ByteBuffer.readByte(field: String): Int {
        require(hasRemaining()) { "Truncated AoS $field" }
        return get().toInt() and 0xFF
    }

    private fun ByteBuffer.readId(): Long {
        require(remaining() >= Long.SIZE_BYTES) { "Truncated AoS id" }
        return long
    }

    private fun ByteBuffer.readU32(): Long {
        require(remaining() >= Int.SIZE_BYTES) { "Truncated AoS u32" }
        return Integer.toUnsignedLong(int)
    }

    private fun ByteBuffer.readFlag(): Boolean = readByte("flag") != 0

    private inline fun <T> ByteBuffer.readOptional(read: () -> T): T? =
        when (val tag = readByte("presence")) {
            0 -> null
            1 -> read()
            else -> throw IllegalArgumentException("Invalid presence flag in AoS payload: $tag")
        }

    private inline fun <T> ByteBuffer.readField(decode: (ByteArray, Int, Int) -> T): T {
        val length = Varint.decode(this).value
        require(length >= 0 && length <= remaining()) { "AoS field exceeds payload bounds" }
        val start = position()
        val end = start + length.toInt()
        position(end)
        return decode(array(), start, end)
    }

    private fun ByteBuffer.readBytes(): ByteArray = readField(ByteArray::copyOfRange)

    private fun ByteBuffer.readString(): String = readField { bytes, start, end ->
        try {
            bytes.decodeToString(start, end, throwOnInvalidSequence = true)
        } catch (ex: CharacterCodingException) {
            throw IllegalArgumentException("Invalid UTF-8 in AoS string payload", ex)
        }
    }
}
