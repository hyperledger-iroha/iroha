package org.hyperledger.iroha.sdk.client

import java.nio.ByteBuffer
import java.nio.ByteOrder
import org.hyperledger.iroha.sdk.address.AccountIdBytes
import org.hyperledger.iroha.sdk.address.AccountIdCommitment
import org.hyperledger.iroha.sdk.address.AccountIdCommitmentException
import org.hyperledger.iroha.sdk.address.AssetDefinitionIdEncoder
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.norito.CRC64
import org.hyperledger.iroha.sdk.numeric.NumericV1Codec

/**
 * An unsigned payment request for wallet review. The checksum detects transmission errors.
 * Confirm the recipient, asset, amount and fees with the payer before signing anything.
 */
class PaymentQrV1 private constructor(
    /** Genesis identity checked against the wallet's trusted network. */
    @JvmField val networkId: NetworkId,
    /** Recipient I105 literal rendered with the wallet's configured chain discriminant. */
    @JvmField val accountId: String,
    /** Canonical positive decimal quantity when the payee specified an amount. */
    @JvmField val amount: String?,
    /** Canonical Base58 asset definition, independent of the payer's balance bucket. */
    @JvmField val assetDefinitionId: String?,
    /** Untrusted text for display to the payer. */
    @JvmField val description: String?,
) {
    companion object {
        private val prefix = "IPAY\u0001".toByteArray(Charsets.US_ASCII)
        private const val MAX_BYTES = 512
        private const val MAX_DESCRIPTION_BYTES = 128
        private const val CHECKSUM_BYTES = Long.SIZE_BYTES
        private val accountOffset = prefix.size + NetworkId.BYTE_LENGTH
        private val jsonOffset = accountOffset + AccountIdCommitment.ID_LENGTH

        /**
         * Encode a payment request as ASCII digits for a numeric-mode QR symbol.
         * Supply at least one request field. For address sharing alone, use the I105 literal.
         * Throws [IllegalArgumentException] for invalid, noncanonical or oversized inputs.
         */
        @JvmStatic
        fun encode(
            networkId: NetworkId,
            chainDiscriminant: Int,
            accountId: String,
            amount: String? = null,
            assetDefinitionId: String? = null,
            description: String? = null,
        ): String {
            // The longest canonical I105 is a six-character sentinel and 66 BMP symbols.
            require(accountId.length <= 72) { "Payment recipient is too long" }
            val id = recipient { AccountIdBytes.fromI105ForDiscriminant(accountId, chainDiscriminant) }
            require(id.toI105(chainDiscriminant) == accountId) { "Expected a canonical I105 recipient" }
            val payload = prefix + networkId.bytes() + id.bytes + metadata(amount, assetDefinitionId, description)
            require(payload.size + CHECKSUM_BYTES <= MAX_BYTES) { "Payment QR exceeds 512 bytes" }
            val frame = ByteBuffer.allocate(payload.size + CHECKSUM_BYTES).order(ByteOrder.LITTLE_ENDIAN)
                .put(payload).putLong(CRC64.compute(payload)).array()
            return buildString {
                for (i in frame.indices step 2) {
                    val first = frame[i].toInt() and 0xff
                    if (i + 1 < frame.size) {
                        val pair = (first shl 8) or (frame[i + 1].toInt() and 0xff)
                        append(pair.toString().padStart(5, '0'))
                    } else {
                        append(first.toString().padStart(3, '0'))
                    }
                }
            }
        }

        /**
         * Decode a numeric payment QR using independently configured network settings.
         * Rejects other networks and noncanonical frames with [IllegalArgumentException].
         */
        @JvmStatic
        fun decode(digits: String, expectedNetworkId: NetworkId, chainDiscriminant: Int): PaymentQrV1 {
            val frame = unpack(digits)
            val end = frame.size - CHECKSUM_BYTES
            val checksum = ByteBuffer.wrap(frame).order(ByteOrder.LITTLE_ENDIAN).getLong(end)
            require(checksum == CRC64.compute(ByteBuffer.wrap(frame, 0, end))) { "Payment QR checksum mismatch" }
            require(frame.copyOfRange(0, prefix.size).contentEquals(prefix)) { "Unsupported payment QR" }
            require(frame.copyOfRange(prefix.size, accountOffset).contentEquals(expectedNetworkId.bytes())) {
                "Payment QR is for another network"
            }
            val id = recipient { AccountIdBytes.parse(frame.copyOfRange(accountOffset, jsonOffset)) }
            val json = frame.copyOfRange(jsonOffset, end)
            val fields = try {
                JsonParser.parse(json.toString(Charsets.UTF_8)) as? Map<*, *>
            } catch (error: IllegalStateException) {
                throw IllegalArgumentException("Malformed payment QR metadata", error)
            }
            require(fields != null) { "Expected a payment QR object" }
            val amount = fields["amount"] as? String
            val asset = fields["assetDefinitionId"] as? String
            val description = fields["description"] as? String
            // Exact bytes also reject invalid UTF-8, extra keys, nulls and alternate spellings.
            require(metadata(amount, asset, description).contentEquals(json)) { "Noncanonical payment QR metadata" }
            return PaymentQrV1(expectedNetworkId, id.toI105(chainDiscriminant), amount, asset, description)
        }

        private inline fun recipient(parse: () -> AccountIdBytes): AccountIdBytes = try {
            parse()
        } catch (error: AccountIdCommitmentException) {
            throw IllegalArgumentException("Invalid payment recipient", error)
        }

        private fun metadata(amount: String?, assetDefinitionId: String?, description: String?): ByteArray {
            require(assetDefinitionId != null || description != null) { "Expected payment request fields" }
            if (assetDefinitionId != null) {
                require(
                    assetDefinitionId.length <= MAX_BYTES && AssetDefinitionIdEncoder.isCanonicalAddress(assetDefinitionId),
                ) { "Expected a canonical asset definition ID" }
            }
            if (amount != null) {
                require(assetDefinitionId != null) { "Payment amount requires an asset definition" }
                require(
                    amount.length <= MAX_BYTES && NumericV1Codec.decodeQuantityJson(amount).mantissa.signum() > 0,
                ) { "Expected a positive payment amount" }
            }
            if (description != null) {
                require(
                    description.length in 1..MAX_DESCRIPTION_BYTES &&
                        Charsets.UTF_8.newEncoder().canEncode(description) &&
                        description.toByteArray(Charsets.UTF_8).size <= MAX_DESCRIPTION_BYTES &&
                        description.none {
                            it.code in 0..0x1f || it.code in 0x7f..0x9f || it.code == 0x61c ||
                                it.code in 0x200e..0x200f || it.code in 0x2028..0x202e || it.code in 0x2066..0x2069
                        },
                ) { "Invalid payment description" }
            }
            val fields = mapOf("amount" to amount, "assetDefinitionId" to assetDefinitionId, "description" to description)
            return JsonEncoder.encode(fields.filterValues { it != null }).toByteArray(Charsets.UTF_8)
        }

        private fun unpack(digits: String): ByteArray {
            require(digits.length <= MAX_BYTES / 2 * 5 && digits.all { it in '0'..'9' }) { "Invalid payment QR digits" }
            val tail = digits.length % 5
            require(tail == 0 || tail == 3) { "Invalid payment QR group length" }
            val size = digits.length / 5 * 2 + if (tail == 3) 1 else 0
            require(size > jsonOffset + CHECKSUM_BYTES) { "Truncated payment QR" }
            val frame = ByteBuffer.allocate(size) // Each digit group represents a big-endian word.
            for (i in digits.indices step 5) {
                val end = minOf(i + 5, digits.length)
                val value = digits.substring(i, end).toInt()
                if (end - i == 5) {
                    require(value <= 0xffff) { "Payment QR word overflow" }
                    frame.putShort(value.toShort())
                } else {
                    require(value <= 0xff) { "Payment QR byte overflow" }
                    frame.put(value.toByte())
                }
            }
            return frame.array()
        }
    }
}
