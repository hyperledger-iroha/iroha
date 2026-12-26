// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
package org.hyperledger.iroha.sdk.offline

import java.nio.ByteBuffer
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission
import org.hyperledger.iroha.sdk.norito.CRC64
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.SchemaHash

/**
 * A complete, explicitly selected PQ exchange record. The signed IPM1 bytes stay
 * untouched. Parsing validates framing only and never authorizes a wallet operation.
 * Neither the issuer nor a public key can be selected by this untrusted record.
 */
class IrohaPeerSpartanPqMessageV1(
    val message: IrohaPeerWireMessageV1,
    signature: ByteArray,
) {
    private val endorsement: ByteArray

    init {
        require(message.canonicalPayload.profile == IrohaPeerPayloadProfile.KAGEMUSHA_SPARTAN_PAYMENT_V3 &&
            message.encoding == IrohaPeerContentEncodingV1.NONE && message.byteCount in MIN_IPM1..MAX_IPM1)
        require(signature.size == SIGNATURE_BYTES)
        endorsement = signature.copyOf()
    }

    /** The original reviewed or released IPM1 bytes. */
    fun original(): ByteArray = message.encode()

    /** Detached plain ML-DSA-65 signature, checked against the full transcript by the caller. */
    fun signature(): ByteArray = endorsement.copyOf()

    /** One canonical Norito record for transport outside the unchanged IPM1 carriers. */
    fun encode(): ByteArray {
        val bytes = original()
        val body = NoritoEncoder(FLAGS).apply {
            writeLength(bytes.size.toLong(), true)
            writeBytes(bytes)
            writeLength(endorsement.size.toLong(), true)
            writeBytes(endorsement)
        }.toByteArray()
        return NoritoHeader(schema, body.size, CRC64.compute(body), FLAGS, NoritoHeader.COMPRESSION_NONE)
            .encode() + body
    }

    override fun toString() = "IrohaPeerSpartanPqMessageV1([REDACTED])"

    companion object {
        private const val FLAGS = NoritoHeader.COMPACT_LEN
        // Payment has both the smallest structural carrier and the largest permitted one.
        private const val MIN_IPM1 = IrohaPeerWireMessageV1.HEADER_LENGTH + IrohaPeerWalletPaymentV1.HEADER_BYTES + 2
        private const val MAX_IPM1 = IrohaPeerWireMessageV1.HEADER_LENGTH + IrohaPeerWalletPaymentV1.MAXIMUM_BYTES
        private const val SIGNATURE_BYTES = SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH
        private val schema = SchemaHash.hash16("iroha.kagemusha.spartan.pq.Message.v1")

        private const val MIN_BYTES = NoritoHeader.HEADER_LENGTH + MIN_IPM1 + SIGNATURE_BYTES + 3

        /** Includes header and both field lengths for the maximum Payment. */
        const val MAX_BYTES = NoritoHeader.HEADER_LENGTH + MAX_IPM1 + SIGNATURE_BYTES + 4

        /** Require the expected step. Never reinterpret unsigned IPM1 as this profile. */
        @JvmStatic
        fun decode(bytes: ByteArray, expected: IrohaPeerPayloadKind): IrohaPeerSpartanPqMessageV1 {
            require(bytes.size in MIN_BYTES..MAX_BYTES)
            val frame = NoritoHeader.decodeView(ByteBuffer.wrap(bytes.copyOf()), schema)
            require(frame.header.flags == FLAGS && frame.header.compression == NoritoHeader.COMPRESSION_NONE)
            // No optional header padding. readLength requires shortest varints for both raw fields.
            require(frame.header.payloadLength == bytes.size - NoritoHeader.HEADER_LENGTH)
            frame.header.validateChecksum(frame.payload)
            val reader = NoritoDecoder(frame.payload, FLAGS)
            val size = reader.readLength(true)
            require(size in MIN_IPM1.toLong()..MAX_IPM1.toLong() &&
                size + 2 + SIGNATURE_BYTES == reader.remaining().toLong())
            val original = reader.readBytes(size.toInt())
            require(reader.readLength(true) == SIGNATURE_BYTES.toLong() && reader.remaining() == SIGNATURE_BYTES)
            val message = IrohaPeerWireMessageV1.decode(
                original, IrohaPeerPayloadProfile.KAGEMUSHA_SPARTAN_PAYMENT_V3, expected,
            )
            return IrohaPeerSpartanPqMessageV1(message, reader.readBytes(SIGNATURE_BYTES))
        }
    }
}
