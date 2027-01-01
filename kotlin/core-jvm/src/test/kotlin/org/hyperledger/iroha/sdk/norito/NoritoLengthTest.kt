package org.hyperledger.iroha.sdk.norito

import java.nio.ByteBuffer
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class NoritoLengthTest {
    @Test
    fun `array and buffer varints consume the same canonical prefix`() {
        for (value in listOf(0L, 127L, 128L, Long.MAX_VALUE, Long.MIN_VALUE, -1L)) {
            val out = java.io.ByteArrayOutputStream()
            Varint.writeUnsigned(out, value)
            val bytes = byteArrayOf(42) + out.toByteArray() + byteArrayOf(43)
            val buffer = ByteBuffer.wrap(bytes)
            buffer.position(1)
            val expected = Varint.DecodeResult(value, 1 + Varint.unsignedLength(value))
            assertEquals(expected, Varint.decode(bytes, 1))
            assertEquals(expected, Varint.decode(buffer))
            assertEquals(43, buffer.get().toInt())
        }
        for (last in listOf(0, 2, 127, 128, 255)) {
            val bytes = ByteArray(9) { 0x80.toByte() } + byteArrayOf(last.toByte(), 42)
            val buffer = ByteBuffer.wrap(bytes)
            assertFailsWith<IllegalArgumentException> { Varint.decode(bytes, 0) }
            assertFailsWith<IllegalArgumentException> { Varint.decode(buffer) }
            assertEquals(10, buffer.position())
        }
    }

    @Test
    fun `signature byte and bundle counts must fit their framed payloads before allocation`() {
        val signatures = NoritoAdapters.byteVecAdapter()
        val bundle = NoritoAdapters.sequence(signatures)
        for (layout in listOf(WireLayout.COMPACT, WireLayout.FIXED, WireLayout.DENSE)) {
            val bytes = byteArrayOf(1, 2, 3)
            val encoded = NoritoCodec.encodeBare(listOf(bytes), bundle, layout)
            assertContentEquals(bytes, NoritoCodec.decodeBare(encoded, bundle, layout).single())
            val count = NoritoEncoder(layout).apply { writeCount(Int.MAX_VALUE.toLong()) }.toByteArray()
            assertFailsWith<IllegalArgumentException> { NoritoCodec.decodeBare(count, signatures, layout) }
            assertFailsWith<IllegalArgumentException> { NoritoCodec.decodeBare(count, bundle, layout) }
        }
    }

    @Test
    fun `map counts must fit their framed entries before allocation`() {
        val adapter = NoritoAdapters.map(NoritoAdapters.stringAdapter(), NoritoAdapters.stringAdapter())
        for (layout in listOf(WireLayout.COMPACT, WireLayout.FIXED, WireLayout.DENSE)) {
            val value = mapOf("" to "", "key" to "value")
            val encoded = NoritoCodec.encodeBare(value, adapter, layout)
            assertEquals(value, NoritoCodec.decodeBare(encoded, adapter, layout))
            val oversized = NoritoEncoder(layout).apply {
                writeCount(Int.MAX_VALUE.toLong())
                writeBytes(ByteArray(64))
            }.toByteArray()
            val error = assertFailsWith<IllegalArgumentException> {
                NoritoCodec.decodeBare(oversized, adapter, layout)
            }
            assertEquals("Map count exceeds the payload", error.message)
        }
    }

    @Test
    fun `a small compressed frame cannot request an unbounded payload`() {
        val adapter = NoritoAdapters.stringAdapter()
        val frame = NoritoCodec.encode(
            "value", "test::Text", adapter, NoritoCodec.DEFAULT_FLAGS, CompressionConfig.zstd(3),
        )
        assertEquals("value", NoritoCodec.decode(frame, adapter, "test::Text"))
        // The header declares the decompressed length at bytes 23..31.
        ByteBuffer.wrap(frame).order(java.nio.ByteOrder.LITTLE_ENDIAN)
            .putLong(23, NoritoCompression.MAX_DECOMPRESSED_BYTES + 1L)
        for (decode in listOf(
            { NoritoCodec.decode(frame, adapter, "test::Text") },
            { NoritoCodec.decode(ByteBuffer.wrap(frame), adapter, "test::Text") },
        )) {
            val error = assertFailsWith<IllegalArgumentException> { decode() }
            assertEquals(true, error.message?.contains("the limit is"), error.message)
        }
    }

    @Test
    fun `fixed lengths must fit the JVM buffer range`() {
        assertEquals(0L, fixedLength(0L).decoder().readLength(false))
        assertEquals(4L, fixedLength(4L).decoder().readLength(false))
        assertEquals(
            Int.MAX_VALUE.toLong(),
            fixedLength(Int.MAX_VALUE.toLong()).decoder().readLength(false),
        )

        assertFailsWith<IllegalArgumentException> {
            fixedLength(0x1_0000_0004L).decoder().readLength(false)
        }
        assertFailsWith<IllegalArgumentException> {
            byteArrayOf(4, 0, 0, 0, 0, 0, 0, 0x80.toByte()).decoder().readLength(false)
        }
    }

    @Test
    fun `compact lengths must fit the JVM buffer range`() {
        assertEquals(0L, byteArrayOf(0).decoder().readLength(true))
        assertEquals(4L, byteArrayOf(4).decoder().readLength(true))
        assertEquals(
            Int.MAX_VALUE.toLong(),
            byteArrayOf(
                0xFF.toByte(),
                0xFF.toByte(),
                0xFF.toByte(),
                0xFF.toByte(),
                0x07,
            ).decoder().readLength(true),
        )

        assertFailsWith<IllegalArgumentException> {
            byteArrayOf(
                0x84.toByte(),
                0x80.toByte(),
                0x80.toByte(),
                0x80.toByte(),
                0x10,
            ).decoder().readLength(true)
        }
    }

    @Test
    fun `raw byte vector rejects a high-bit length that aliases its payload size`() {
        val forged = byteArrayOf(4, 0, 0, 0, 0, 0, 0, 0x80.toByte(), 1, 2, 3, 4)

        assertFailsWith<IllegalArgumentException> {
            NoritoAdapters.rawByteVecAdapter().decode(forged.decoder())
        }

        val canonical = fixedLength(4L) + byteArrayOf(1, 2, 3, 4)
        assertContentEquals(
            byteArrayOf(1, 2, 3, 4),
            NoritoAdapters.rawByteVecAdapter().decode(canonical.decoder()),
        )
    }

    private fun ByteArray.decoder(): NoritoDecoder = NoritoDecoder(this, 0)

    private fun fixedLength(value: Long): ByteArray = ByteArray(Long.SIZE_BYTES) { index ->
        (value ushr (index * Byte.SIZE_BITS)).toByte()
    }
}
