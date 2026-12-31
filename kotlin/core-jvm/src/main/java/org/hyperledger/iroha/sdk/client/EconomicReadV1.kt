// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.client

import java.io.ByteArrayOutputStream
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.SchemaHash

/**
 * One signed SORA Parliament economic read: its path and the identities its answer must repeat.
 *
 * [checked] accepts the canonical frame of exactly this record, network, subject and account.
 * The balances behind them stay undecoded.
 */
internal class EconomicReadV1 private constructor(
    private val record: Record,
    val path: String,
    ids: List<String>,
    accountId: String?,
) {
    /** A response type and the zero bytes its alignment puts after the header. */
    private enum class Record(val padding: Int) {
        FacilityReadV1(8),
        MandateReadV1(0),
        OrderReadV1(0),
        ReceiptReadV1(0),
        PetitionReadV1(0),
        ParticipationReadV1(0),
        OwnParticipationReadV1(0),
    }

    private val subject: ByteArray = ByteArrayOutputStream().apply {
        for (id in ids) {
            // Each element of a fixed byte array carries its own length.
            write(2 * ID_BYTES)
            for (index in 0 until ID_BYTES) {
                write(1)
                write(id.substring(2 * index, 2 * index + 2).toInt(16))
            }
        }
        if (accountId != null) {
            val account = TransferWirePayloadEncoder.encodeAccountIdPayload(accountId)
            check(account.size < 0x80) { "AccountId payload needs a longer length prefix" }
            write(account.size)
            write(account, 0, account.size)
        }
    }.toByteArray()

    /** Return [frame] itself when it answers this read on [network]. */
    fun checked(frame: ByteArray, network: NetworkId): ByteArray {
        val (header, payload) = NoritoHeader.decode(frame, SchemaHash.hash16("$RECORDS::${record.name}"))
        require(
            header.flags == NoritoHeader.COMPACT_LEN && header.compression == NoritoHeader.COMPRESSION_NONE &&
                frame.size == NoritoHeader.HEADER_LENGTH + record.padding + payload.size,
        ) { "$CONTEXT is not the canonical frame of ${record.name}" }
        header.validateChecksum(payload)
        require(matches(payload, 0, byteArrayOf(NetworkId.BYTE_LENGTH.toByte()) + network.bytes())) {
            "$CONTEXT belongs to another network"
        }
        require(payload.size > HEIGHT_START && payload[HEIGHT_START].toInt() == Long.SIZE_BYTES) {
            "$CONTEXT has no block height"
        }
        require(matches(payload, HEIGHT_START + 1 + Long.SIZE_BYTES, subject)) { "$CONTEXT describes another record" }
        return frame
    }

    companion object {
        const val MAXIMUM_BYTES: Long = 32L * 1024L
        const val CONTEXT = "economic read"
        private const val RECORDS = "iroha_data_model::governance::economics::reads"
        private const val BASE = "/v1/gov/economics"
        private const val ID_BYTES = 32
        private const val HEIGHT_START = 1 + NetworkId.BYTE_LENGTH

        fun facility(facilityId: String, accountId: String): EconomicReadV1 {
            val id = exactId(facilityId, "facilityId")
            return EconomicReadV1(Record.FacilityReadV1, "$BASE/facilities/$id", listOf(id), accountId)
        }

        fun mandate(mandateId: String): EconomicReadV1 {
            val id = exactId(mandateId, "mandateId")
            return EconomicReadV1(Record.MandateReadV1, "$BASE/mandates/$id", listOf(id), null)
        }

        fun order(orderId: String): EconomicReadV1 {
            val id = exactId(orderId, "orderId")
            return EconomicReadV1(Record.OrderReadV1, "$BASE/orders/$id", listOf(id), null)
        }

        fun receipt(operationId: String): EconomicReadV1 {
            val id = exactId(operationId, "operationId")
            return EconomicReadV1(Record.ReceiptReadV1, "$BASE/receipts/$id", listOf(id), null)
        }

        fun petition(facilityId: String, caseId: String): EconomicReadV1 {
            val ids = listOf(exactId(facilityId, "facilityId"), exactId(caseId, "caseId"))
            return EconomicReadV1(
                Record.PetitionReadV1, "$BASE/facilities/${ids[0]}/petitions/${ids[1]}", ids, null,
            )
        }

        fun participation(facilityId: String): EconomicReadV1 {
            val id = exactId(facilityId, "facilityId")
            return EconomicReadV1(
                Record.ParticipationReadV1, "$BASE/facilities/$id/participation", listOf(id), null,
            )
        }

        fun ownParticipation(facilityId: String, accountId: String): EconomicReadV1 {
            val id = exactId(facilityId, "facilityId")
            return EconomicReadV1(
                Record.OwnParticipationReadV1, "$BASE/facilities/$id/participation/me", listOf(id), accountId,
            )
        }

        private fun exactId(value: String, name: String): String {
            require(value.length == 2 * ID_BYTES && value.all { it in '0'..'9' || it in 'a'..'f' }) {
                "$name must be exactly ${2 * ID_BYTES} lowercase hexadecimal characters"
            }
            return value
        }

        private fun matches(payload: ByteArray, offset: Int, expected: ByteArray): Boolean =
            payload.size >= offset + expected.size && expected.indices.all { payload[offset + it] == expected[it] }
    }
}
