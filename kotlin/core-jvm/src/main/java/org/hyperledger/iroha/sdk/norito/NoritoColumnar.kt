// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.norito

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.util.function.ToLongFunction

private const val DESC_U64_BYTES_BOOL_VALUE = 0x14
private const val DESC_U64_OPTSTR_BOOL_VALUE = 0x1B
private const val DESC_U64_OPTU32_BOOL_VALUE = 0x1C
private const val DESC_U64_DELTA_STR_BOOL = 0x53
private const val DESC_U64_DELTA_BYTES_BOOL = 0x54
private const val DESC_U64_DELTA_OPTSTR_BOOL = 0x5B
private const val DESC_U64_DELTA_OPTU32_BOOL = 0x5C
private const val DESC_U64_DICT_STR_BOOL = 0x93
private const val DESC_U64_OPTIONAL_BYTES = 0x71
private const val DESC_U64_ENUM_BOOL = 0x61
private const val DESC_U64_DELTA_ENUM_BOOL = 0x63
private const val DESC_U64_ENUM_BOOL_CODEDELTA = 0x65
private const val DESC_U64_DELTA_ENUM_BOOL_CODEDELTA = 0x67
private const val DESC_U64_ENUM_BOOL_DICT = 0xE1
private const val DESC_U64_DELTA_ENUM_BOOL_DICT = 0xE3
private const val DESC_U64_ENUM_BOOL_DICT_CODEDELTA = 0xE5
private const val DESC_U64_DELTA_ENUM_BOOL_DICT_CODEDELTA = 0xE7

private const val TAG_ENUM_NAME = 0
private const val TAG_ENUM_CODE = 1

private const val ADAPTIVE_TAG_AOS = 0x00
private const val ADAPTIVE_TAG_NCB = 0x01

private const val AOS_NCB_SMALL_N = 64
private const val COMBO_NO_DELTA_SMALL_N_IF_EMPTY = 2
private const val DELTA_MIN_ROWS = 2
private const val COMBO_ENABLE_ID_DELTA = true
private const val COMBO_ENABLE_NAME_DICT = true
private const val COMBO_DICT_RATIO_MAX = 0.40
private const val COMBO_DICT_AVG_LEN_MIN = 8.0
private const val U32_MAX = 0xFFFF_FFFFL

object NoritoColumnar {

    const val DESC_U64_STR_BOOL = 0x13
    const val DESC_U64_BYTES = 0x21
    const val DESC_U64_BYTES_BOOL = DESC_U64_BYTES_BOOL_VALUE
    const val DESC_U64_OPTSTR_BOOL = DESC_U64_OPTSTR_BOOL_VALUE
    const val DESC_U64_OPTU32_BOOL = DESC_U64_OPTU32_BOOL_VALUE

    data class StrBoolRow(
        @JvmField val id: Long,
        @JvmField val name: String,
        @JvmField val flag: Boolean,
    )

    sealed interface EnumValue

    data class EnumName(@JvmField val name: String) : EnumValue

    data class EnumCode(@JvmField val code: Long) : EnumValue {
        init {
            require(code in 0..U32_MAX) { "code must fit into u32" }
        }
    }

    data class EnumBoolRow(
        @JvmField val id: Long,
        @JvmField val value: EnumValue,
        @JvmField val flag: Boolean,
    )

    class BytesRow(
        @JvmField val id: Long,
        data: ByteArray,
    ) {
        private val _data: ByteArray = data.copyOf()

        val data: ByteArray get() = _data.copyOf()

        internal fun dataRaw(): ByteArray = _data

        override fun equals(other: Any?): Boolean {
            if (this === other) return true
            if (other !is BytesRow) return false
            return id == other.id && _data.contentEquals(other._data)
        }

        override fun hashCode(): Int = 31 * id.hashCode() + _data.contentHashCode()
    }

    class BytesOptionalRow(
        @JvmField val id: Long,
        data: ByteArray?,
    ) {
        private val _data: ByteArray? = data?.copyOf()

        val isPresent: Boolean get() = _data != null

        val data: ByteArray? get() = _data?.copyOf()

        internal fun dataRaw(): ByteArray? = _data

        override fun equals(other: Any?): Boolean {
            if (this === other) return true
            if (other !is BytesOptionalRow) return false
            if (id != other.id) return false
            return when {
                _data == null && other._data == null -> true
                _data != null && other._data != null -> _data.contentEquals(other._data)
                else -> false
            }
        }

        override fun hashCode(): Int = 31 * id.hashCode() + (_data?.contentHashCode() ?: 0)
    }

    data class OptionalStringBoolRow(
        @JvmField val id: Long,
        @JvmField val value: String?,
        @JvmField val flag: Boolean,
    )

    data class OptionalU32BoolRow(
        @JvmField val id: Long,
        @JvmField val value: Long?,
        @JvmField val flag: Boolean,
    ) {
        init {
            require(value == null || value in 0..U32_MAX) { "value must fit into u32" }
        }
    }

    class BytesBoolRow(
        @JvmField val id: Long,
        data: ByteArray,
        @JvmField val flag: Boolean,
    ) {
        private val _data: ByteArray = data.copyOf()

        val data: ByteArray get() = _data.copyOf()

        internal fun dataRaw(): ByteArray = _data

        override fun equals(other: Any?): Boolean {
            if (this === other) return true
            if (other !is BytesBoolRow) return false
            return id == other.id && flag == other.flag && _data.contentEquals(other._data)
        }

        override fun hashCode(): Int = 31 * (31 * id.hashCode() + _data.contentHashCode()) + flag.hashCode()
    }

    @JvmStatic
    fun encodeNcbU64StrBool(rows: List<StrBoolRow>): ByteArray {
        val dictionary = nameDictionary(rows) { it.name }
        val fixedIds = dictionary != null ||
            (rows.size <= COMBO_NO_DELTA_SMALL_N_IF_EMPTY && rows.any { it.name.isEmpty() })
        val descriptor = if (dictionary == null) DESC_U64_STR_BOOL else DESC_U64_DICT_STR_BOOL
        val deltaDescriptor = if (fixedIds) null else DESC_U64_DELTA_STR_BOOL
        val out = startBlock(rows, descriptor, deltaDescriptor) { it.id }
        writeNames(out, rows, dictionary) { it.name }
        writeBits(out, rows) { it.flag }
        return out.toByteArray()
    }

    @JvmStatic
    fun encodeRowsU64StrBoolAdaptive(rows: List<StrBoolRow>): ByteArray =
        encodeAdaptive(rows, NoritoAoS::encodeU64StrBool, ::encodeNcbU64StrBool)

    @JvmStatic
    fun decodeRowsU64StrBoolAdaptive(payload: ByteArray): List<StrBoolRow> =
        decodeAdaptive(payload, NoritoAoS::decodeU64StrBool, ::decodeNcbU64StrBool)

    @JvmStatic
    fun decodeNcbU64StrBool(data: ByteArray): List<StrBoolRow> {
        require(data.size >= 5) { "NCB payload too short" }
        val n = readU32(data, 0)
        val desc = data[4].toInt() and 0xFF
        require(desc == DESC_U64_STR_BOOL || desc == DESC_U64_DELTA_STR_BOOL || desc == DESC_U64_DICT_STR_BOOL) {
            "Unsupported descriptor 0x${"%02x".format(desc)}"
        }
        val (ids, idEnd) = decodeIds(data, 5, n, desc == DESC_U64_DELTA_STR_BOOL, "string")
        val nameStart = checkedAlign(data, idEnd, 4)
        val (names, nameEnd) = decodeNames(data, nameStart, n, desc == DESC_U64_DICT_STR_BOOL)
        val flags = readFlags(data, nameEnd, n)
        return List(n) { i -> StrBoolRow(ids[i], names[i], bitIsSet(flags, i)) }
    }

    @JvmStatic
    fun encodeNcbU64EnumBool(rows: List<EnumBoolRow>): ByteArray {
        val names = ArrayList<String>()
        val codes = ArrayList<Long>()
        val tags = ByteArray(rows.size)
        for ((i, row) in rows.withIndex()) {
            when (val value = row.value) {
                is EnumName -> {
                    tags[i] = TAG_ENUM_NAME.toByte()
                    names.add(value.name)
                }
                is EnumCode -> {
                    tags[i] = TAG_ENUM_CODE.toByte()
                    codes.add(value.code)
                }
            }
        }
        val dictionary = nameDictionary(names) { it }
        val deltaCodes = deltasSaveSpace(codes, 4) { it }
        val descriptor = (if (dictionary == null) DESC_U64_ENUM_BOOL else DESC_U64_ENUM_BOOL_DICT) or
            (if (deltaCodes) 0x04 else 0)
        val out = startBlock(rows, descriptor, descriptor or 0x02) { it.id }
        out.write(tags)
        writeNames(out, names, dictionary) { it }
        padTo(out, 4)
        writeIntegers(out, codes, deltaCodes, { it }) { writeU32(out, it.toInt()) }
        writeBits(out, rows) { it.flag }
        return out.toByteArray()
    }

    @JvmStatic
    fun encodeRowsU64EnumBoolAdaptive(rows: List<EnumBoolRow>): ByteArray =
        encodeAdaptive(rows, NoritoAoS::encodeU64EnumBool, ::encodeNcbU64EnumBool)

    @JvmStatic
    fun decodeRowsU64EnumBoolAdaptive(payload: ByteArray): List<EnumBoolRow> =
        decodeAdaptive(payload, NoritoAoS::decodeU64EnumBool, ::decodeNcbU64EnumBool)

    @JvmStatic
    fun decodeNcbU64EnumBool(data: ByteArray): List<EnumBoolRow> {
        require(data.size >= 5) { "NCB enum payload too short" }
        val n = readU32(data, 0)
        val descriptor = parseEnumDescriptor(data[4].toInt() and 0xFF)
        val (ids, idEnd) = decodeIds(data, 5, n, descriptor.deltaIds, "enum")
        require(n <= data.size - idEnd) { "NCB enum payload truncated (tags)" }
        val tags = data.copyOfRange(idEnd, idEnd + n)
        var nameCount = 0
        for (tag in tags) {
            val value = tag.toInt() and 0xFF
            if (value == TAG_ENUM_NAME) {
                nameCount += 1
            } else {
                require(value == TAG_ENUM_CODE) { "Invalid enum tag: $value" }
            }
        }
        val codeCount = n - nameCount
        val nameStart = checkedAlign(data, idEnd + n, 4)
        val (names, nameEnd) = decodeNames(data, nameStart, nameCount, descriptor.nameDict)
        // The code column is aligned even when there are no Code rows.
        var offset = checkedAlign(data, nameEnd, 4)
        val codes = ArrayList<Long>(codeCount)
        if (codeCount > 0) {
            if (descriptor.codeDelta) {
                require(offset + 4 <= data.size) { "NCB enum payload truncated (code base)" }
                val base = Integer.toUnsignedLong(readU32(data, offset))
                offset += 4
                codes.add(base)
                var prev = base
                while (codes.size < codeCount) {
                    val res = Varint.decode(data, offset)
                    offset = res.nextOffset
                    val delta = zigzagDecode(res.value)
                    val next = prev + delta
                    require(next in 0..U32_MAX) { "NCB enum code delta out of range" }
                    codes.add(next)
                    prev = next
                }
            } else {
                for (i in 0 until codeCount) {
                    require(offset + 4 <= data.size) { "NCB enum payload truncated (codes)" }
                    codes.add(Integer.toUnsignedLong(readU32(data, offset)))
                    offset += 4
                }
            }
        }
        val flags = readFlags(data, offset, n)
        var nameIndex = 0
        var codeIndex = 0
        return List(n) { i ->
            val value = if (tags[i].toInt() == TAG_ENUM_NAME) {
                EnumName(names[nameIndex++])
            } else {
                EnumCode(codes[codeIndex++])
            }
            EnumBoolRow(ids[i], value, bitIsSet(flags, i))
        }
    }

    @JvmStatic
    fun encodeNcbU64Bytes(rows: List<BytesRow>): ByteArray {
        val out = startBlock(rows, DESC_U64_BYTES) { it.id }
        writeBytes(out, rows) { it.dataRaw() }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64Bytes(data: ByteArray): List<BytesRow> {
        require(data.size >= 5) { "NCB payload too short" }
        var offset = 0
        val n = readU32(data, offset)
        offset += 4
        val desc = data[offset++].toInt() and 0xFF
        require(desc == DESC_U64_BYTES) { "Unsupported descriptor 0x${"%02x".format(desc)}" }
        val ids = ArrayList<Long>(n)
        offset = align(offset, 8)
        for (i in 0 until n) {
            ids.add(readU64(data, offset))
            offset += 8
        }
        offset = align(offset, 4)
        val offs = IntArray(n + 1)
        for (i in 0..n) {
            offs[i] = readU32(data, offset)
            offset += 4
        }
        val blobLen = offs[n]
        require(offset + blobLen <= data.size) { "Invalid blob length in columnar payload" }
        val blob = data.copyOfRange(offset, offset + blobLen)
        offset += blobLen
        require(offset == data.size) { "Trailing bytes after columnar decode" }
        val rows = ArrayList<BytesRow>(n)
        for (i in 0 until n) {
            val start = offs[i]
            val end = offs[i + 1]
            require(start <= end && end <= blob.size) { "Invalid offset table in columnar payload" }
            rows.add(BytesRow(ids[i], blob.copyOfRange(start, end)))
        }
        return rows
    }

    @JvmStatic
    fun encodeRowsU64BytesAdaptive(rows: List<BytesRow>): ByteArray =
        encodeAdaptive(rows, NoritoAoS::encodeU64Bytes, ::encodeNcbU64Bytes)

    @JvmStatic
    fun decodeRowsU64BytesAdaptive(payload: ByteArray): List<BytesRow> =
        decodeAdaptive(payload, NoritoAoS::decodeU64Bytes, ::decodeNcbU64Bytes)

    @JvmStatic
    fun encodeNcbU64OptionalBytes(rows: List<BytesOptionalRow>): ByteArray {
        val out = startBlock(rows, DESC_U64_OPTIONAL_BYTES) { it.id }
        writeBytes(out, rows) { it.dataRaw() }
        writeBits(out, rows) { it.isPresent }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64OptionalBytes(data: ByteArray): List<BytesOptionalRow> {
        require(data.size >= 5) { "NCB payload too short" }
        var offset = 0
        val n = readU32(data, offset)
        offset += 4
        val desc = data[offset++].toInt() and 0xFF
        require(desc == DESC_U64_OPTIONAL_BYTES) { "Unsupported descriptor 0x${"%02x".format(desc)}" }
        val ids = ArrayList<Long>(n)
        offset = align(offset, 8)
        for (i in 0 until n) {
            ids.add(readU64(data, offset))
            offset += 8
        }
        offset = align(offset, 4)
        val offs = IntArray(n + 1)
        for (i in 0..n) {
            offs[i] = readU32(data, offset)
            offset += 4
        }
        val blobLen = offs[n]
        require(offset + blobLen <= data.size) { "Invalid blob length in optional columnar payload" }
        val blob = data.copyOfRange(offset, offset + blobLen)
        offset += blobLen
        val bitBytes = (n + 7) / 8
        require(offset + bitBytes <= data.size) { "Optional columnar payload missing presence bitmap" }
        val flags = data.copyOfRange(offset, offset + bitBytes)
        offset += bitBytes
        require(offset == data.size) { "Trailing bytes after optional columnar decode" }
        val rows = ArrayList<BytesOptionalRow>(n)
        for (i in 0 until n) {
            val present = ((flags[i / 8].toInt() shr (i % 8)) and 1) != 0
            val start = offs[i]
            val end = offs[i + 1]
            require(start <= end && end <= blob.size) { "Invalid offset table in optional columnar payload" }
            if (present) {
                rows.add(BytesOptionalRow(ids[i], blob.copyOfRange(start, end)))
            } else {
                require(end == start) { "Absent entry must have zero-length slice" }
                rows.add(BytesOptionalRow(ids[i], null))
            }
        }
        return rows
    }

    @JvmStatic
    fun encodeNcbU64OptionalStringBool(rows: List<OptionalStringBoolRow>): ByteArray {
        val out = startBlock(rows, DESC_U64_OPTSTR_BOOL, DESC_U64_DELTA_OPTSTR_BOOL) { it.id }
        writePresence(out, rows) { it.value != null }
        writeNameTable(out, rows) { it.value }
        writeBits(out, rows) { it.flag }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64OptionalStringBool(data: ByteArray): List<OptionalStringBoolRow> {
        require(data.size >= 5) { "NCB optional string payload too short" }
        val n = readU32(data, 0)
        val desc = data[4].toInt() and 0xFF
        require(desc == DESC_U64_OPTSTR_BOOL || desc == DESC_U64_DELTA_OPTSTR_BOOL) {
            "Unsupported descriptor 0x${"%02x".format(desc)}"
        }
        val (ids, idEnd) = decodeIds(data, 5, n, desc == DESC_U64_DELTA_OPTSTR_BOOL, "optional string")
        val (presence, nameStart) = readPresence(data, idEnd, n)
        val (names, nameEnd) = decodeNames(data, nameStart, countSetBits(presence))
        val flags = readFlags(data, nameEnd, n)
        var presentIndex = 0
        return List(n) { i ->
            val value = if (bitIsSet(presence, i)) names[presentIndex++] else null
            OptionalStringBoolRow(ids[i], value, bitIsSet(flags, i))
        }
    }

    @JvmStatic
    fun encodeRowsU64OptionalStringBoolAdaptive(rows: List<OptionalStringBoolRow>): ByteArray =
        encodeAdaptive(rows, NoritoAoS::encodeU64OptionalStringBool, ::encodeNcbU64OptionalStringBool)

    @JvmStatic
    fun decodeRowsU64OptionalStringBoolAdaptive(payload: ByteArray): List<OptionalStringBoolRow> =
        decodeAdaptive(payload, NoritoAoS::decodeU64OptionalStringBool, ::decodeNcbU64OptionalStringBool)

    @JvmStatic
    fun encodeNcbU64OptionalU32Bool(rows: List<OptionalU32BoolRow>): ByteArray {
        val out = startBlock(rows, DESC_U64_OPTU32_BOOL, DESC_U64_DELTA_OPTU32_BOOL) { it.id }
        writePresence(out, rows) { it.value != null }
        for (row in rows) {
            row.value?.let { writeU32(out, it.toInt()) }
        }
        writeBits(out, rows) { it.flag }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64OptionalU32Bool(data: ByteArray): List<OptionalU32BoolRow> {
        require(data.size >= 5) { "NCB optional u32 payload too short" }
        val n = readU32(data, 0)
        val desc = data[4].toInt() and 0xFF
        require(desc == DESC_U64_OPTU32_BOOL || desc == DESC_U64_DELTA_OPTU32_BOOL) {
            "Unsupported descriptor 0x${"%02x".format(desc)}"
        }
        val (ids, idEnd) = decodeIds(data, 5, n, desc == DESC_U64_DELTA_OPTU32_BOOL, "optional u32")
        val (presence, valueStart) = readPresence(data, idEnd, n)
        val present = countSetBits(presence)
        require(present <= (data.size - valueStart) / 4) { "NCB optional u32 payload truncated (values)" }
        val flags = readFlags(data, valueStart + present * 4, n)
        var presentIndex = 0
        return List(n) { i ->
            val value = if (bitIsSet(presence, i)) {
                Integer.toUnsignedLong(readU32(data, valueStart + presentIndex++ * 4))
            } else {
                null
            }
            OptionalU32BoolRow(ids[i], value, bitIsSet(flags, i))
        }
    }

    @JvmStatic
    fun encodeRowsU64OptionalU32BoolAdaptive(rows: List<OptionalU32BoolRow>): ByteArray =
        encodeAdaptive(rows, NoritoAoS::encodeU64OptionalU32Bool, ::encodeNcbU64OptionalU32Bool)

    @JvmStatic
    fun decodeRowsU64OptionalU32BoolAdaptive(payload: ByteArray): List<OptionalU32BoolRow> =
        decodeAdaptive(payload, NoritoAoS::decodeU64OptionalU32Bool, ::decodeNcbU64OptionalU32Bool)

    @JvmStatic
    fun encodeNcbU64BytesBool(rows: List<BytesBoolRow>): ByteArray {
        val fixedIds = rows.size <= COMBO_NO_DELTA_SMALL_N_IF_EMPTY && rows.any { it.dataRaw().isEmpty() }
        val deltaDescriptor = if (fixedIds) null else DESC_U64_DELTA_BYTES_BOOL
        val out = startBlock(rows, DESC_U64_BYTES_BOOL, deltaDescriptor) { it.id }
        writeBytes(out, rows) { it.dataRaw() }
        writeBits(out, rows) { it.flag }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64BytesBool(data: ByteArray): List<BytesBoolRow> {
        require(data.size >= 5) { "NCB bytes bool payload too short" }
        val n = readU32(data, 0)
        val desc = data[4].toInt() and 0xFF
        require(desc == DESC_U64_BYTES_BOOL || desc == DESC_U64_DELTA_BYTES_BOOL) {
            "Unsupported descriptor 0x${"%02x".format(desc)}"
        }
        val (ids, idEnd) = decodeIds(data, 5, n, desc == DESC_U64_DELTA_BYTES_BOOL, "bytes bool")
        val offsetStart = checkedAlign(data, idEnd, 4)
        val offsets = readOffsetTable(data, offsetStart, n + 1, "bytes bool offsets")
        val blobStart = offsetStart + offsets.size * 4
        val blobLen = offsets.last()
        require(blobLen <= data.size - blobStart) { "NCB bytes bool payload truncated (blob)" }
        validateOffsets(offsets, blobLen, "bytes bool")
        val flags = readFlags(data, blobStart + blobLen, n)
        return List(n) { i ->
            val bytes = data.copyOfRange(blobStart + offsets[i], blobStart + offsets[i + 1])
            BytesBoolRow(ids[i], bytes, bitIsSet(flags, i))
        }
    }

    @JvmStatic
    fun encodeRowsU64BytesBoolAdaptive(rows: List<BytesBoolRow>): ByteArray =
        encodeAdaptive(rows, NoritoAoS::encodeU64BytesBool, ::encodeNcbU64BytesBool)

    @JvmStatic
    fun decodeRowsU64BytesBoolAdaptive(payload: ByteArray): List<BytesBoolRow> =
        decodeAdaptive(payload, NoritoAoS::decodeU64BytesBool, ::decodeNcbU64BytesBool)

    private fun concat(tag: Int, payload: ByteArray): ByteArray {
        val out = ByteArray(payload.size + 1)
        out[0] = tag.toByte()
        System.arraycopy(payload, 0, out, 1, payload.size)
        return out
    }

    private inline fun <T> encodeAdaptive(
        rows: List<T>,
        encodeAos: (List<T>) -> ByteArray,
        encodeNcb: (List<T>) -> ByteArray,
    ): ByteArray {
        val aos = encodeAos(rows)
        if (rows.size <= AOS_NCB_SMALL_N) {
            val ncb = encodeNcb(rows)
            if (ncb.size < aos.size) return concat(ADAPTIVE_TAG_NCB, ncb)
        }
        return concat(ADAPTIVE_TAG_AOS, aos)
    }

    private inline fun <T> decodeAdaptive(
        payload: ByteArray,
        decodeAos: (ByteArray) -> List<T>,
        decodeNcb: (ByteArray) -> List<T>,
    ): List<T> {
        require(payload.isNotEmpty()) { "Adaptive payload is empty" }
        return when (val tag = payload[0].toInt() and 0xFF) {
            ADAPTIVE_TAG_AOS -> decodeAos(payload.copyOfRange(1, payload.size))
            ADAPTIVE_TAG_NCB -> decodeNcb(payload.copyOfRange(1, payload.size))
            else -> throw IllegalArgumentException("Unknown adaptive tag: $tag")
        }
    }

    // A missing delta descriptor means this layout requires fixed-width IDs.
    private fun <T> startBlock(
        rows: List<T>,
        fixedDescriptor: Int,
        deltaDescriptor: Int? = null,
        id: ToLongFunction<T>,
    ): ByteArrayOutputStream {
        val descriptor = if (
            deltaDescriptor != null && COMBO_ENABLE_ID_DELTA && deltasSaveSpace(rows, 8, id::applyAsLong)
        ) {
            deltaDescriptor
        } else {
            fixedDescriptor
        }
        val out = ByteArrayOutputStream()
        writeU32(out, rows.size)
        out.write(descriptor)
        padTo(out, 8)
        writeIntegers(out, rows, descriptor != fixedDescriptor, id::applyAsLong) { writeU64(out, it) }
        return out
    }

    // The signed delta must move the unsigned value in the same direction.
    // Long.MAX_VALUE and Long.MIN_VALUE are consecutive u64 values.
    private fun wrapsUnsigned(previous: Long, delta: Long, current: Long): Boolean =
        (current.toULong() < previous.toULong()) != (delta < 0)

    private inline fun <T> deltasSaveSpace(rows: List<T>, width: Int, value: (T) -> Long): Boolean {
        if (rows.size < DELTA_MIN_ROWS) return false
        // The first value is fixed-width in either layout. Ties stay fixed.
        var remaining = width.toLong() * (rows.size - 1)
        val iterator = rows.iterator()
        var previous = value(iterator.next())
        while (iterator.hasNext()) {
            val current = value(iterator.next())
            val delta = current - previous
            if (wrapsUnsigned(previous, delta, current)) return false
            remaining -= Varint.unsignedLength(zigzagEncode(delta))
            if (remaining <= 0) return false
            previous = current
        }
        return true
    }

    private inline fun <T> writeIntegers(
        out: ByteArrayOutputStream,
        rows: List<T>,
        useDelta: Boolean,
        value: (T) -> Long,
        writeFixed: (Long) -> Unit,
    ) {
        var previous = 0L
        for ((i, row) in rows.withIndex()) {
            val current = value(row)
            if (useDelta && i > 0) {
                Varint.writeUnsigned(out, zigzagEncode(current - previous))
            } else {
                writeFixed(current)
            }
            previous = current
        }
    }

    private fun <T> writeBits(out: ByteArrayOutputStream, rows: List<T>, bit: (T) -> Boolean) {
        var packed = 0
        for ((i, row) in rows.withIndex()) {
            if (bit(row)) packed = packed or (1 shl (i % 8))
            if (i % 8 == 7) {
                out.write(packed)
                packed = 0
            }
        }
        if (rows.size % 8 != 0) out.write(packed)
    }

    private fun <T> writePresence(out: ByteArrayOutputStream, rows: List<T>, present: (T) -> Boolean) {
        val start = out.size()
        writeBits(out, rows, present)
        // The optional column aligns locally, even if delta IDs end mid-word.
        repeat(localPadding(out.size() - start, 4)) { out.write(0) }
    }

    // The encoded bytes already exist. Write their offsets first, then the
    // original byte arrays without staging a second copy of the entire blob.
    private fun <T> writeBytes(out: ByteArrayOutputStream, rows: List<T>, data: (T) -> ByteArray?) {
        padTo(out, 4)
        val blobStart = out.size() + 4L * (rows.size + 1L)
        var end = 0L
        writeU32(out, 0)
        for (row in rows) {
            end += data(row)?.size ?: 0
            require(blobStart + end <= Int.MAX_VALUE) { "NCB byte column exceeds JVM array size" }
            writeU32(out, end.toInt())
        }
        for (row in rows) {
            data(row)?.let { out.write(it) }
        }
    }

    // Preserve first-occurrence codes and the JVM policy's UTF-16 length thresholds.
    private fun <T> nameDictionary(rows: List<T>, name: (T) -> String): Map<String, Int>? {
        if (!COMBO_ENABLE_NAME_DICT || rows.isEmpty()) return null
        val codes = LinkedHashMap<String, Int>()
        var totalLength = 0L
        for (row in rows) {
            val text = name(row)
            totalLength += text.length
            codes.getOrPut(text) { codes.size }
        }
        val ratio = codes.size.toDouble() / rows.size
        val average = totalLength.toDouble() / rows.size
        return if (ratio <= COMBO_DICT_RATIO_MAX && average >= COMBO_DICT_AVG_LEN_MIN) codes else null
    }

    private fun <T> writeNames(
        out: ByteArrayOutputStream,
        rows: List<T>,
        dictionary: Map<String, Int>?,
        name: (T) -> String,
    ) {
        padTo(out, 4)
        if (dictionary == null) {
            writeNameTable(out, rows, name)
            return
        }
        writeU32(out, dictionary.size)
        writeNameTable(out, dictionary.keys) { it }
        padTo(out, 4)
        for (row in rows) writeU32(out, dictionary.getValue(name(row)))
    }

    // Null optional strings have no offset entry. Empty strings repeat the previous one.
    private fun <T> writeNameTable(out: ByteArrayOutputStream, rows: Iterable<T>, name: (T) -> String?) {
        val blob = ByteArrayOutputStream()
        writeU32(out, 0)
        for (row in rows) {
            val text = name(row) ?: continue
            val encoded = text.toByteArray(StandardCharsets.UTF_8)
            require(out.size() + 4L + blob.size() + encoded.size <= Int.MAX_VALUE) {
                "NCB name column exceeds JVM array size"
            }
            blob.write(encoded)
            writeU32(out, blob.size())
        }
        blob.writeTo(out)
    }

    private fun decodeIds(
        data: ByteArray,
        initialOffset: Int,
        n: Int,
        useDelta: Boolean,
        context: String,
    ): DecodeIdsResult {
        var offset = checkedAlign(data, initialOffset, 8)
        // A nonempty delta column needs a full base and at least one byte per gap.
        val minimum = if (useDelta && n > 0) 8L + (n - 1) else 8L * n
        require(n >= 0 && minimum <= data.size - offset) { "Invalid NCB $context row count" }
        val ids = ArrayList<Long>(n)
        if (useDelta && n > 0) {
            ids.add(readU64(data, offset))
            offset += 8
            while (ids.size < n) {
                val res = Varint.decode(data, offset)
                offset = res.nextOffset
                val delta = zigzagDecode(res.value)
                val previous = ids.last()
                val next = previous + delta
                require(!wrapsUnsigned(previous, delta, next)) { "NCB ID delta out of range" }
                ids.add(next)
            }
        } else {
            for (i in 0 until n) {
                ids.add(readU64(data, offset))
                offset += 8
            }
        }
        return DecodeIdsResult(ids, offset)
    }

    private fun checkedAlign(data: ByteArray, offset: Int, alignment: Int, relativeTo: Int = 0): Int {
        val padding = localPadding(offset - relativeTo, alignment)
        require(padding <= data.size - offset) { "Truncated NCB alignment padding" }
        repeat(padding) {
            require(data[offset + it].toInt() == 0) { "Non-zero NCB alignment padding" }
        }
        return offset + padding
    }

    // Read a name column at its aligned start and return the first byte after it.
    private fun decodeNames(
        data: ByteArray,
        initialOffset: Int,
        count: Int,
        useDict: Boolean = false,
    ): Pair<List<String>, Int> {
        var offset = initialOffset
        val entries = if (useDict) {
            require(data.size - offset >= 4) { "NCB payload truncated (dictionary length)" }
            val size = readU32(data, offset)
            offset += 4
            size
        } else {
            count
        }
        val offsets = readOffsetTable(data, offset, entries + 1, "name offsets")
        val blobStart = offset + offsets.size * 4
        val blobLen = offsets.last()
        require(blobLen <= data.size - blobStart) { "NCB payload truncated (name blob)" }
        validateOffsets(offsets, blobLen, "name")
        // A valid UTF-8 blob can still have an offset inside a multibyte character.
        val names = List(entries) { i ->
            decodeUtf8Strict(data, blobStart + offsets[i], blobStart + offsets[i + 1])
        }
        offset = blobStart + blobLen
        if (!useDict) return names to offset

        offset = checkedAlign(data, offset, 4)
        require(count <= (data.size - offset) / 4) { "NCB payload truncated (dictionary codes)" }
        val decoded = List(count) {
            val code = readU32(data, offset)
            offset += 4
            require(code in names.indices) { "Invalid NCB dictionary index" }
            names[code]
        }
        return decoded to offset
    }

    private fun readPresence(data: ByteArray, offset: Int, n: Int): Pair<ByteArray, Int> {
        val bitBytes = (n + 7) / 8
        require(bitBytes <= data.size - offset) { "NCB payload missing presence bitmap" }
        val presence = data.copyOfRange(offset, offset + bitBytes)
        validateBitsetPadding(presence, n, "presence")
        // Presence padding is local to the optional column, including after delta IDs.
        val valueStart = checkedAlign(data, offset + bitBytes, 4, relativeTo = offset)
        return presence to valueStart
    }

    private fun readFlags(data: ByteArray, offset: Int, n: Int): ByteArray {
        require(data.size - offset == (n + 7) / 8) { "Invalid NCB flags length" }
        val flags = data.copyOfRange(offset, data.size)
        validateBitsetPadding(flags, n, "flags")
        return flags
    }

    private fun readOffsetTable(data: ByteArray, offset: Int, count: Int, context: String): IntArray {
        require(count >= 1) { "Offset table must include a sentinel" }
        require(count <= (data.size - offset) / 4) { "NCB payload truncated ($context)" }
        val offs = IntArray(count)
        var cursor = offset
        for (i in 0 until count) {
            offs[i] = readU32(data, cursor)
            cursor += 4
        }
        require(offs[0] == 0) { "Invalid offset table in $context" }
        return offs
    }

    private fun validateOffsets(offs: IntArray, blobLen: Int, context: String) {
        var prev = 0
        for (off in offs) {
            require(off >= prev && off <= blobLen) { "Invalid offset table in $context payload" }
            prev = off
        }
    }

    private fun validateBitsetPadding(bits: ByteArray, rows: Int, context: String) {
        val usedBits = rows % 8
        if (usedBits == 0 || bits.isEmpty()) return
        val mask = 0xFF shl usedBits
        require((bits[bits.size - 1].toInt() and mask) == 0) {
            "Non-zero padding bits in $context bitmap"
        }
    }

    private fun countSetBits(bits: ByteArray): Int {
        var count = 0
        for (bit in bits) {
            count += Integer.bitCount(bit.toInt() and 0xFF)
        }
        return count
    }

    private fun bitIsSet(bits: ByteArray, index: Int): Boolean =
        ((bits[index / 8].toInt() shr (index % 8)) and 1) != 0

    private fun localPadding(length: Int, alignment: Int): Int {
        val mis = length % alignment
        return if (mis == 0) 0 else alignment - mis
    }

    private fun decodeUtf8Strict(bytes: ByteArray, start: Int, end: Int): String = try {
        StandardCharsets.UTF_8
            .newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
            .decode(ByteBuffer.wrap(bytes, start, end - start))
            .toString()
    } catch (ex: CharacterCodingException) {
        throw IllegalArgumentException("Invalid UTF-8 in columnar string payload", ex)
    }

    private fun zigzagEncode(value: Long): Long = (value shl 1) xor (value shr 63)

    private fun zigzagDecode(value: Long): Long = (value ushr 1) xor -(value and 1L)

    private fun writeU32(out: ByteArrayOutputStream, value: Int) {
        out.write(value and 0xFF)
        out.write((value ushr 8) and 0xFF)
        out.write((value ushr 16) and 0xFF)
        out.write((value ushr 24) and 0xFF)
    }

    private fun writeU64(out: ByteArrayOutputStream, value: Long) {
        out.write((value and 0xFF).toInt())
        out.write(((value ushr 8) and 0xFF).toInt())
        out.write(((value ushr 16) and 0xFF).toInt())
        out.write(((value ushr 24) and 0xFF).toInt())
        out.write(((value ushr 32) and 0xFF).toInt())
        out.write(((value ushr 40) and 0xFF).toInt())
        out.write(((value ushr 48) and 0xFF).toInt())
        out.write(((value ushr 56) and 0xFF).toInt())
    }

    private fun padTo(out: ByteArrayOutputStream, alignment: Int) {
        val mis = out.size() % alignment
        if (mis != 0) {
            val pad = alignment - mis
            out.write(ByteArray(pad), 0, pad)
        }
    }

    private fun align(offset: Int, alignment: Int): Int {
        val mis = offset % alignment
        return if (mis == 0) offset else offset + (alignment - mis)
    }

    private fun readU32(data: ByteArray, offset: Int): Int =
        (data[offset].toInt() and 0xFF) or
            ((data[offset + 1].toInt() and 0xFF) shl 8) or
            ((data[offset + 2].toInt() and 0xFF) shl 16) or
            ((data[offset + 3].toInt() and 0xFF) shl 24)

    private fun readU64(data: ByteArray, offset: Int): Long {
        var value = 0L
        for (i in 0 until 8) {
            value = value or ((data[offset + i].toLong() and 0xFF) shl (8 * i))
        }
        return value
    }

    private fun parseEnumDescriptor(desc: Int): EnumDescriptor = when (desc) {
        DESC_U64_ENUM_BOOL -> EnumDescriptor(deltaIds = false, nameDict = false, codeDelta = false)
        DESC_U64_DELTA_ENUM_BOOL -> EnumDescriptor(deltaIds = true, nameDict = false, codeDelta = false)
        DESC_U64_ENUM_BOOL_CODEDELTA -> EnumDescriptor(deltaIds = false, nameDict = false, codeDelta = true)
        DESC_U64_DELTA_ENUM_BOOL_CODEDELTA -> EnumDescriptor(deltaIds = true, nameDict = false, codeDelta = true)
        DESC_U64_ENUM_BOOL_DICT -> EnumDescriptor(deltaIds = false, nameDict = true, codeDelta = false)
        DESC_U64_DELTA_ENUM_BOOL_DICT -> EnumDescriptor(deltaIds = true, nameDict = true, codeDelta = false)
        DESC_U64_ENUM_BOOL_DICT_CODEDELTA -> EnumDescriptor(deltaIds = false, nameDict = true, codeDelta = true)
        DESC_U64_DELTA_ENUM_BOOL_DICT_CODEDELTA -> EnumDescriptor(deltaIds = true, nameDict = true, codeDelta = true)
        else -> throw IllegalArgumentException("Unsupported enum descriptor 0x${"%02x".format(desc)}")
    }

    private data class EnumDescriptor(val deltaIds: Boolean, val nameDict: Boolean, val codeDelta: Boolean)

    private data class DecodeIdsResult(val ids: List<Long>, val offset: Int)
}
