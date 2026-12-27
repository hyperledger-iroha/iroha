// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.norito

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.charset.CharacterCodingException
import java.util.BitSet
import java.util.function.ToLongFunction

private const val DESC_U64_DELTA_STR_BOOL = 0x53
private const val DESC_U64_DELTA_BYTES_BOOL = 0x54
private const val DESC_U64_DELTA_OPTSTR_BOOL = 0x5B
private const val DESC_U64_DELTA_OPTU32_BOOL = 0x5C
private const val DESC_U64_DICT_STR_BOOL = 0x93
private const val DESC_U64_OPTIONAL_BYTES = 0x71
private const val DESC_U64_ENUM_BOOL = 0x61
private const val ENUM_DELTA_IDS = 0x02
private const val ENUM_DELTA_CODES = 0x04
private const val ENUM_NAME_DICTIONARY = 0x80
private const val ENUM_OPTIONS = ENUM_DELTA_IDS or ENUM_DELTA_CODES or ENUM_NAME_DICTIONARY

private const val TAG_ENUM_NAME = 0
private const val TAG_ENUM_CODE = 1

private const val ADAPTIVE_TAG_AOS = 0x00
private const val ADAPTIVE_TAG_NCB = 0x01

private const val AOS_NCB_SMALL_N = 64
private const val COMBO_NO_DELTA_SMALL_N_IF_EMPTY = 2
private const val DELTA_MIN_ROWS = 2
private const val COMBO_DICT_RATIO_MAX = 0.40
private const val COMBO_DICT_AVG_LEN_MIN = 8.0
private const val U32_MAX = 0xFFFF_FFFFL

object NoritoColumnar {

    const val DESC_U64_STR_BOOL = 0x13
    const val DESC_U64_BYTES = 0x21
    const val DESC_U64_BYTES_BOOL = 0x14
    const val DESC_U64_OPTSTR_BOOL = 0x1B
    const val DESC_U64_OPTU32_BOOL = 0x1C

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
        val names = rows.asSequence().map { it.name }
        val dictionary = nameDictionary(names, rows.size)
        val fixedIds = dictionary != null ||
            (rows.size <= COMBO_NO_DELTA_SMALL_N_IF_EMPTY && rows.any { it.name.isEmpty() })
        val descriptor = if (dictionary == null) DESC_U64_STR_BOOL else DESC_U64_DICT_STR_BOOL
        val deltaDescriptor = if (fixedIds) null else DESC_U64_DELTA_STR_BOOL
        val out = startBlock(rows, descriptor, deltaDescriptor) { it.id }
        out.names(names, rows.size, dictionary)
        out.bits(rows) { it.flag }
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
        val block = Block(data, "string")
        val ids = block.ids(DESC_U64_STR_BOOL, DESC_U64_DELTA_STR_BOOL, DESC_U64_DICT_STR_BOOL)
        block.align(4)
        val names = block.names(ids.size, block.descriptor == DESC_U64_DICT_STR_BOOL)
        val flags = block.flags()
        return List(ids.size) { i -> StrBoolRow(ids[i], names[i], flags[i]) }
    }

    @JvmStatic
    fun encodeNcbU64EnumBool(rows: List<EnumBoolRow>): ByteArray {
        val names = rows.asSequence().mapNotNull { (it.value as? EnumName)?.name }
        val codes = rows.asSequence().mapNotNull { it.value as? EnumCode }
        val nameCount = rows.count { it.value is EnumName }
        val dictionary = nameDictionary(names, nameCount)
        val deltaCodes = deltasSaveSpace(codes, rows.size - nameCount, Int.SIZE_BYTES) { it.code }
        val descriptor = DESC_U64_ENUM_BOOL or
            (if (dictionary != null) ENUM_NAME_DICTIONARY else 0) or
            (if (deltaCodes) ENUM_DELTA_CODES else 0)
        val out = startBlock(rows, descriptor, descriptor or ENUM_DELTA_IDS) { it.id }
        for (row in rows) {
            when (row.value) {
                is EnumName -> out.write(TAG_ENUM_NAME)
                is EnumCode -> out.write(TAG_ENUM_CODE)
            }
        }
        out.names(names, nameCount, dictionary)
        out.align(4)
        out.integers(codes, Int.SIZE_BYTES, deltaCodes) { it.code }
        out.bits(rows) { it.flag }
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
        val block = Block(data, "enum")
        val descriptor = block.descriptor
        require(descriptor and ENUM_OPTIONS.inv() == DESC_U64_ENUM_BOOL) { "Unsupported NCB enum descriptor" }
        val ids = block.ids(descriptor and ENUM_DELTA_IDS != 0)
        val tags = block.bytes(ids.size)
        val nameCount = ids.indices.count { i ->
            when (tags[i].toInt()) {
                TAG_ENUM_NAME -> true
                TAG_ENUM_CODE -> false
                else -> throw IllegalArgumentException("Invalid enum tag")
            }
        }
        block.align(4)
        val names = block.names(nameCount, descriptor and ENUM_NAME_DICTIONARY != 0)
        // The code column is aligned even when there are no Code rows.
        block.align(4)
        val codes = block.codes(ids.size - nameCount, descriptor and ENUM_DELTA_CODES != 0)
        val flags = block.flags()
        var nameIndex = 0
        var codeIndex = 0
        return List(ids.size) { i ->
            val value = if (tags[i].toInt() == TAG_ENUM_NAME) {
                EnumName(names[nameIndex++])
            } else {
                EnumCode(codes[codeIndex++])
            }
            EnumBoolRow(ids[i], value, flags[i])
        }
    }

    @JvmStatic
    fun encodeNcbU64Bytes(rows: List<BytesRow>): ByteArray {
        val out = startBlock(rows, DESC_U64_BYTES) { it.id }
        out.bytes(rows.asSequence().map { it.dataRaw() }, rows.size)
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64Bytes(data: ByteArray): List<BytesRow> {
        val block = Block(data, "bytes")
        val ids = block.ids(DESC_U64_BYTES)
        val offsets = block.byteOffsets()
        block.finish()
        return List(ids.size) { i -> BytesRow(ids[i], data.copyOfRange(offsets[i], offsets[i + 1])) }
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
        out.bytes(rows.asSequence().map { it.dataRaw() }, rows.size)
        out.bits(rows) { it.isPresent }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64OptionalBytes(data: ByteArray): List<BytesOptionalRow> {
        val block = Block(data, "optional bytes")
        val ids = block.ids(DESC_U64_OPTIONAL_BYTES)
        val offsets = block.byteOffsets()
        val presence = block.flags()
        return List(ids.size) { i ->
            val start = offsets[i]
            val end = offsets[i + 1]
            require(presence[i] || start == end) { "Absent entry must have zero-length slice" }
            BytesOptionalRow(ids[i], if (presence[i]) data.copyOfRange(start, end) else null)
        }
    }

    @JvmStatic
    fun encodeNcbU64OptionalStringBool(rows: List<OptionalStringBoolRow>): ByteArray {
        val out = startBlock(rows, DESC_U64_OPTSTR_BOOL, DESC_U64_DELTA_OPTSTR_BOOL) { it.id }
        val present = out.presence(rows) { it.value != null }
        out.nameTable(rows.asSequence().mapNotNull { it.value }, present)
        out.bits(rows) { it.flag }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64OptionalStringBool(data: ByteArray): List<OptionalStringBoolRow> {
        val block = Block(data, "optional string")
        val ids = block.ids(DESC_U64_OPTSTR_BOOL, DESC_U64_DELTA_OPTSTR_BOOL)
        val presence = block.presence()
        val names = block.names(presence.cardinality())
        val flags = block.flags()
        var index = 0
        return List(ids.size) { i ->
            OptionalStringBoolRow(ids[i], if (presence[i]) names[index++] else null, flags[i])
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
        out.presence(rows) { it.value != null }
        for (row in rows) {
            row.value?.let { out.u32(it.toInt()) }
        }
        out.bits(rows) { it.flag }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64OptionalU32Bool(data: ByteArray): List<OptionalU32BoolRow> {
        val block = Block(data, "optional u32")
        val ids = block.ids(DESC_U64_OPTU32_BOOL, DESC_U64_DELTA_OPTU32_BOOL)
        val presence = block.presence()
        val codes = block.codes(presence.cardinality())
        val flags = block.flags()
        var index = 0
        return List(ids.size) { i ->
            OptionalU32BoolRow(ids[i], if (presence[i]) codes[index++] else null, flags[i])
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
        out.bytes(rows.asSequence().map { it.dataRaw() }, rows.size)
        out.bits(rows) { it.flag }
        return out.toByteArray()
    }

    @JvmStatic
    fun decodeNcbU64BytesBool(data: ByteArray): List<BytesBoolRow> {
        val block = Block(data, "bytes")
        val ids = block.ids(DESC_U64_BYTES_BOOL, DESC_U64_DELTA_BYTES_BOOL)
        val offsets = block.byteOffsets()
        val flags = block.flags()
        return List(ids.size) { i -> BytesBoolRow(ids[i], data.copyOfRange(offsets[i], offsets[i + 1]), flags[i]) }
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
    ): BlockWriter {
        val ids = rows.asSequence()
        val delta = deltaDescriptor != null && deltasSaveSpace(ids, rows.size, Long.SIZE_BYTES, id::applyAsLong)
        return BlockWriter().apply {
            u32(rows.size)
            write(if (delta) deltaDescriptor else fixedDescriptor)
            align(8)
            integers(ids, Long.SIZE_BYTES, delta, id::applyAsLong)
        }
    }

    // The signed delta must move the unsigned value in the same direction.
    // Long.MAX_VALUE and Long.MIN_VALUE are consecutive u64 values.
    private fun wrapsUnsigned(previous: Long, delta: Long, current: Long): Boolean =
        (current.toULong() < previous.toULong()) != (delta < 0)

    private inline fun <T> deltasSaveSpace(
        rows: Sequence<T>,
        count: Int,
        width: Int,
        value: (T) -> Long,
    ): Boolean {
        if (count < DELTA_MIN_ROWS) return false
        // The first value is fixed-width in either layout. Ties stay fixed.
        var remaining = width.toLong() * (count - 1)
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

    // Preserve first-occurrence codes and the JVM policy's UTF-16 length thresholds.
    private fun nameDictionary(names: Sequence<String>, count: Int): Map<String, Int>? {
        // Once the next distinct name exceeds the ratio, no later row can restore it.
        val maxEntries = (count * COMBO_DICT_RATIO_MAX).toInt()
        if (maxEntries == 0) return null
        val codes = LinkedHashMap<String, Int>()
        var totalLength = 0L
        for (name in names) {
            totalLength += name.length
            codes.getOrPut(name) {
                if (codes.size == maxEntries) return null
                codes.size
            }
        }
        return codes.takeIf { totalLength.toDouble() / count >= COMBO_DICT_AVG_LEN_MIN }
    }

    // Each encoder owns its stream. Append individual tag, integer and
    // varint bytes locally and let ByteArrayOutputStream handle growth.
    private class BlockWriter : ByteArrayOutputStream() {
        override fun write(value: Int) {
            if (count == buf.size) super.write(value) else buf[count++] = value.toByte()
        }

        fun u32(value: Int) = fixed(value.toLong(), Int.SIZE_BYTES)

        fun fixed(value: Long, width: Int) {
            for (i in 0 until width) write((value ushr (8 * i)).toInt())
        }

        fun align(width: Int, relativeTo: Int = 0) {
            repeat(localPadding(size() - relativeTo, width)) { write(0) }
        }

        inline fun <T> integers(rows: Sequence<T>, width: Int, delta: Boolean, value: (T) -> Long) {
            var previous = 0L
            for ((i, row) in rows.withIndex()) {
                val current = value(row)
                if (delta && i > 0) {
                    Varint.writeUnsigned(this, zigzagEncode(current - previous))
                } else {
                    fixed(current, width)
                }
                previous = current
            }
        }

        fun <T> bits(rows: List<T>, bit: (T) -> Boolean): Int {
            var packed = 0
            var set = 0
            for ((i, row) in rows.withIndex()) {
                if (bit(row)) {
                    packed = packed or (1 shl (i % 8))
                    set++
                }
                if (i % 8 == 7) {
                    write(packed)
                    packed = 0
                }
            }
            if (rows.size % 8 != 0) write(packed)
            return set
        }

        fun <T> presence(rows: List<T>, present: (T) -> Boolean): Int {
            // Align relative to this bitmap, even if delta IDs end mid-word.
            val start = size()
            val set = bits(rows, present)
            align(4, relativeTo = start)
            return set
        }

        fun names(names: Sequence<String>, nameCount: Int, dictionary: Map<String, Int>?) {
            align(4)
            if (dictionary == null) {
                nameTable(names, nameCount)
                return
            }
            u32(dictionary.size)
            nameTable(dictionary.keys.asSequence(), dictionary.size)
            align(4)
            for (name in names) u32(dictionary.getValue(name))
        }

        fun bytes(values: Sequence<ByteArray?>, entries: Int) {
            align(4)
            fields(values, entries, "byte")
        }

        fun nameTable(names: Sequence<String>, entries: Int) {
            fields(names.map { it.encodeToByteArray() }, entries, "name")
        }

        // Reserve the offsets in the same stream as the blob. Strings arrive
        // already filtered for presence. Absent byte fields repeat an offset.
        private fun fields(values: Sequence<ByteArray?>, entries: Int, kind: String) {
            val start = count + 4L * (entries + 1L)
            require(start <= Int.MAX_VALUE) { "NCB $kind column exceeds JVM array size" }
            var offset = count + 4
            while (count < start) write(0)
            for (bytes in values) {
                if (bytes != null) {
                    require(bytes.size <= Int.MAX_VALUE - count) { "NCB $kind column exceeds JVM array size" }
                    write(bytes, 0, bytes.size)
                }
                // write() can grow the stream. Always use the current buffer.
                val end = count - start.toInt()
                for (i in 0 until Int.SIZE_BYTES) buf[offset++] = (end ushr (8 * i)).toByte()
            }
        }
    }

    private class Block(private val data: ByteArray, private val context: String) {
        private val input = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)
        private val size: Int
        val descriptor: Int

        init {
            require(data.size >= 5) { "NCB payload too short" }
            size = input.int
            descriptor = input.get().toInt() and 0xFF
        }

        fun ids(fixed: Int, delta: Int? = null, dictionary: Int? = null): LongArray {
            require(descriptor == fixed || descriptor == delta || descriptor == dictionary) {
                "Unsupported NCB $context descriptor"
            }
            return ids(descriptor == delta)
        }

        fun ids(useDelta: Boolean): LongArray {
            align(8)
            return integers(size, Long.SIZE_BYTES, useDelta)
        }

        fun codes(count: Int, useDelta: Boolean = false): LongArray =
            integers(count, Int.SIZE_BYTES, useDelta)

        private fun integers(count: Int, width: Int, useDelta: Boolean): LongArray {
            // A nonempty delta column needs a full base and at least one byte per gap.
            val minimum = if (useDelta && count > 0) width.toLong() + count - 1 else width.toLong() * count
            require(count >= 0 && minimum <= input.remaining()) { "Invalid NCB $context row count" }
            val values = LongArray(count)
            for (i in values.indices) {
                if (!useDelta || i == 0) {
                    values[i] = if (width == Long.SIZE_BYTES) input.long else Integer.toUnsignedLong(input.int)
                    continue
                }
                val previous = values[i - 1]
                val delta = zigzagDecode(Varint.decode(input).value)
                val next = previous + delta
                if (width == Long.SIZE_BYTES) {
                    require(!wrapsUnsigned(previous, delta, next)) { "NCB ID delta out of range" }
                } else {
                    require(next in 0..U32_MAX) { "NCB enum code delta out of range" }
                }
                values[i] = next
            }
            return values
        }

        fun align(alignment: Int, relativeTo: Int = 0) {
            val padding = localPadding(input.position() - relativeTo, alignment)
            require(padding <= input.remaining()) { "Truncated NCB alignment padding" }
            repeat(padding) { require(input.get().toInt() == 0) { "Nonzero NCB alignment padding" } }
        }

        fun byteOffsets(): IntArray {
            align(4)
            return offsets(size)
        }

        // Validate relative offsets and return absolute ranges into the original input.
        private fun offsets(count: Int): IntArray {
            // Each entry needs one u32 offset, plus the mandatory initial zero.
            require(count in 0 until input.remaining() / 4) { "Invalid NCB offset count" }
            val start = input.position() + 4 * (count + 1)
            require(input.int == 0) { "NCB offsets must start at zero" }
            val offsets = IntArray(count + 1)
            offsets[0] = start
            var previous = 0
            for (i in 1..count) {
                val end = input.int
                require(end in previous..(data.size - start)) { "Invalid NCB offset" }
                offsets[i] = start + end
                previous = end
            }
            input.position(offsets.last())
            return offsets
        }

        fun names(count: Int, dictionary: Boolean = false): List<String> {
            val entries = if (dictionary) {
                require(input.remaining() >= 4) { "Missing NCB dictionary size" }
                input.int
            } else {
                count
            }
            val offsets = offsets(entries)
            val names = List(entries) { i -> decodeUtf8Strict(data, offsets[i], offsets[i + 1]) }
            if (!dictionary) return names
            align(4)
            require(count <= input.remaining() / 4) { "Truncated NCB dictionary indices" }
            return List(count) {
                val index = input.int
                require(index in names.indices) { "Invalid NCB dictionary index" }
                names[index]
            }
        }

        fun bytes(count: Int): ByteBuffer {
            require(count in 0..input.remaining()) { "NCB $context payload truncated" }
            val column = input.slice()
            column.limit(count)
            input.position(input.position() + count)
            return column
        }

        private fun bitmap(): BitSet {
            val bits = BitSet.valueOf(bytes((size + 7) / 8))
            require(bits.length() <= size) { "Nonzero unused NCB bitmap bits" }
            return bits
        }

        fun presence(): BitSet {
            val start = input.position()
            val bits = bitmap()
            // The sparse column aligns relative to its own start, even after delta IDs.
            align(4, relativeTo = start)
            return bits
        }

        fun flags(): BitSet = bitmap().also { finish() }

        fun finish() {
            require(!input.hasRemaining()) { "Trailing bytes after NCB $context payload" }
        }
    }

    private fun localPadding(length: Int, alignment: Int): Int {
        val mis = length % alignment
        return if (mis == 0) 0 else alignment - mis
    }

    private fun decodeUtf8Strict(bytes: ByteArray, start: Int, end: Int): String = try {
        bytes.decodeToString(start, end, throwOnInvalidSequence = true)
    } catch (ex: CharacterCodingException) {
        throw IllegalArgumentException("Invalid UTF-8 in columnar string payload", ex)
    }

    private fun zigzagEncode(value: Long): Long = (value shl 1) xor (value shr 63)

    private fun zigzagDecode(value: Long): Long = (value ushr 1) xor -(value and 1L)
}
