package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.client.TairaTestnetProfile
import org.hyperledger.iroha.sdk.core.model.WirePayload
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder.Batch
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder.BatchLeg
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder.BatchMode
import org.hyperledger.iroha.sdk.norito.CRC64
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs

/** Compare complete instruction frames to Rust, including mode and receipt correlation. */
class TransferAssetBatchWirePayloadEncoderParityTest {
    private val rows = FixtureGeneratorRunner.run("transfer-asset-batch")
    private val chain = TairaTestnetProfile.I105_DISCRIMINANT
    private val legs = listOf(
        BatchLeg("first", rows[2], rows[3], rows[4], "100"),
        BatchLeg("second", rows[2], rows[3], rows[5], "25.5"),
    )

    @Test
    fun bothSettlementModesMatchRustAndKeepTheExactOrder() {
        for ((index, mode) in listOf(BatchMode.ATOMIC, BatchMode.INDEPENDENT).withIndex()) {
            val instruction = TransferWirePayloadEncoder.encodeAssetTransferBatch(mode, legs)
            assertEquals("iroha.transfer_batch", instruction.name)
            val wire = assertIs<WirePayload>(instruction.payload).payloadBytes
            val rust = FixtureGeneratorRunner.hexToBytes(rows[index])
            assertContentEquals(rust, wire)
            val decoded = TransferWirePayloadEncoder.decodeAssetTransferBatchPayload(rust, chain)
            assertEquals(mode, decoded.mode)
            assertEquals(legs.size, decoded.entries.size)
            decoded.entries.zip(legs).forEach { (actual, expected) ->
                assertEquals(expected.legId, actual.legId)
                assertEquals(expected.sourceAccountId, actual.sourceAccountId)
                assertEquals(expected.destinationAccountId, actual.destinationAccountId)
                assertEquals(expected.assetDefinitionId, actual.assetDefinitionId)
                assertEquals(expected.amount, actual.amount)
            }
        }
    }

    @Test
    fun invalidTermsAndScopedAssetLiteralsCannotChangeTheSignedFields() {
        for (id in listOf("", " ", " padded", "padded ", "\u0085next", "space\u2007", "\uD800")) {
            assertFailsWith<IllegalArgumentException> { BatchLeg(id, rows[2], rows[3], rows[4], "1") }
        }
        for (amount in listOf("0", "-1", "01", "1.0", "1e2")) {
            assertFailsWith<IllegalArgumentException> { BatchLeg("one", rows[2], rows[3], rows[4], amount) }
        }
        val input = legs.toMutableList()
        val batch = Batch(BatchMode.INDEPENDENT, input)
        input.clear()
        assertEquals(legs, batch.entries)
        for (invalid in listOf(
            emptyList(), listOf(legs.first(), legs.first()),
            listOf(BatchLeg("one", rows[2], rows[3], rows[4] + "#" + rows[2] + "#dataspace:7", "1")),
            listOf(BatchLeg("two", "bad account", rows[3], rows[4], "1")),
        )) {
            assertFailsWith<IllegalArgumentException> {
                TransferWirePayloadEncoder.encodeAssetTransferBatch(BatchMode.ATOMIC, invalid)
            }
        }
    }

    @Test
    fun malformedCountUnknownModeAndAlteredContentsAreRejectedEvenWithValidChecksum() {
        val wire = FixtureGeneratorRunner.hexToBytes(rows[0])
        val frame = NoritoHeader.decode(wire, null)
        val valid = frame.payload
        fun reject(payload: ByteArray) {
            val header = NoritoHeader(
                schemaHash = frame.header.schemaHash, payloadLength = payload.size,
                checksum = CRC64.compute(payload), flags = frame.header.flags,
                compression = NoritoHeader.COMPRESSION_NONE, minor = frame.header.minor,
            )
            assertFailsWith<IllegalArgumentException> {
                TransferWirePayloadEncoder.decodeAssetTransferBatchPayload(header.encode() + payload, chain)
            }
        }
        val cursor = NoritoDecoder(valid, frame.header.flags)
        assertEquals(4L, cursor.readLength(true))
        val mode = valid.size - cursor.remaining()
        assertEquals(0L, cursor.readUInt(32))
        reject(valid.copyOf().apply { this[mode] = 2 })
        assertEquals(cursor.readLength(true), cursor.remaining().toLong())
        val count = valid.size - cursor.remaining()
        assertEquals(2L, cursor.readCount())
        reject(valid.copyOf().apply { fill(0, count, count + 8) })
        reject(valid.copyOf().apply { fill(127, count, count + 4) })
        reject(valid + 0)
        reject(valid.copyOf(valid.size - 1))
        val id = "first".toByteArray()
        val offset = valid.asList().windowed(id.size).indexOf(id.asList())
        require(offset >= 0)
        reject(valid.copyOf().apply { this[offset] = -1 })
        reject(valid.copyOf().apply { this[offset] = 32 })

        val other = BatchLeg("other", rows[2], rows[3], rows[5], "25.5")
        val encoded = TransferWirePayloadEncoder.encodeAssetTransferBatch(BatchMode.ATOMIC, listOf(legs.first(), other))
        val duplicate = NoritoHeader.decode(assertIs<WirePayload>(encoded.payload).payloadBytes, null).payload
        val second = duplicate.asList().windowed(id.size).indexOf("other".toByteArray().asList())
        require(second > offset)
        reject(duplicate.apply { id.copyInto(this, second) })
    }
}
