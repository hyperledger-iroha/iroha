package org.hyperledger.iroha.sdk.kaigi

import java.math.BigDecimal
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiWirePayloadEncoderV1
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder
import org.hyperledger.iroha.sdk.numeric.KotodamaQuantity

/**
 * What the host charges for a call. Members agree to it one by one, when a deposit repeats it.
 *
 * [assetDefinitionId] is the canonical Base58 literal and [pricePerMinute] a canonical decimal.
 * [claimWindowMs] is the time the host has to claim after a member leaves or the call closes.
 */
class KaigiTariffV1(
    @JvmField val assetDefinitionId: String,
    @JvmField val pricePerMinute: String,
    @JvmField val claimWindowMs: Long,
) {
    private val asset = TransferWirePayloadEncoder.encodeAssetDefinitionIdPayload(assetDefinitionId)

    init {
        if (quantity(pricePerMinute).signum() == 0) throw invalidStatement("the price per minute must be positive")
        if (claimWindowMs !in CLAIM_WINDOW_MIN_MS..CLAIM_WINDOW_MAX_MS) {
            throw invalidStatement("the claim window must be $CLAIM_WINDOW_MIN_MS to $CLAIM_WINDOW_MAX_MS ms")
        }
    }

    internal fun payload(): ByteArray = KaigiWirePayloadEncoderV1.struct(
        asset, TransferWirePayloadEncoder.encodeQuantityPayload(pricePerMinute),
        KaigiWirePayloadEncoderV1.uint(claimWindowMs, 64),
    )

    override fun equals(other: Any?): Boolean = other is KaigiTariffV1 &&
        assetDefinitionId == other.assetDefinitionId && pricePerMinute == other.pricePerMinute &&
        claimWindowMs == other.claimWindowMs

    override fun hashCode(): Int = listOf(assetDefinitionId, pricePerMinute, claimWindowMs).hashCode()

    companion object {
        /** Shortest claim window, 10 minutes. */
        const val CLAIM_WINDOW_MIN_MS: Long = 600_000

        /** Longest claim window, 24 hours. */
        const val CLAIM_WINDOW_MAX_MS: Long = 86_400_000

        internal fun quantity(value: String): BigDecimal =
            KotodamaQuantity.parseCanonical(value).let { BigDecimal(it.mantissa, it.scale) }
    }
}
