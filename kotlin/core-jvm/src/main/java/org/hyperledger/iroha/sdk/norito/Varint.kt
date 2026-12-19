// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.norito

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer

/** 7-bit little-endian varint helpers. */
object Varint {
    @JvmStatic
    fun encode(value: Long): ByteArray {
        require(value >= 0) { "Varint cannot encode negative values" }
        val out = ByteArrayOutputStream(unsignedLength(value))
        writeUnsigned(out, value)
        return out.toByteArray()
    }

    /** Count seven-bit groups in a u64 bit pattern, including one byte for zero. */
    internal fun unsignedLength(value: Long): Int {
        val bits = Long.SIZE_BITS - value.countLeadingZeroBits()
        return maxOf(1, (bits + 6) / 7)
    }

    /** Write all 64 bits of a ZigZag value, including a possible tenth byte. */
    internal fun writeUnsigned(out: ByteArrayOutputStream, value: Long) {
        var remaining = value
        do {
            val bits = (remaining and 0x7F).toInt()
            remaining = remaining ushr 7
            out.write(if (remaining == 0L) bits else bits or 0x80)
        } while (remaining != 0L)
    }

    @JvmStatic
    fun decode(data: ByteArray, offset: Int): DecodeResult {
        var index = offset
        val value = readUnsigned {
            require(index in data.indices) { "Unexpected end of data while decoding varint" }
            data[index++]
        }
        return DecodeResult(value, index)
    }

    @JvmStatic
    fun decode(buffer: ByteBuffer): DecodeResult {
        val value = readUnsigned {
            require(buffer.hasRemaining()) { "Unexpected end of data while decoding varint" }
            buffer.get()
        }
        return DecodeResult(value, buffer.position())
    }

    private inline fun readUnsigned(next: () -> Byte): Long {
        var result = 0L
        for (shift in 0..63 step 7) {
            val byte = next().toInt()
            val chunk = byte and 0x7F
            require(shift != 63 || chunk <= 1) { "Varint exceeds 64 bits" }
            result = result or (chunk.toLong() shl shift)
            if (byte and 0x80 == 0) {
                require(shift == 0 || chunk != 0) { "Varint is not canonically encoded" }
                return result
            }
        }
        throw IllegalArgumentException("Varint exceeds 64 bits")
    }

    data class DecodeResult(
        @JvmField val value: Long,
        @JvmField val nextOffset: Int,
    ) {
        /** Record-style accessor for Java interop. */
        fun value(): Long = value

        /** Record-style accessor for Java interop. */
        fun nextOffset(): Int = nextOffset
    }
}
