package org.hyperledger.iroha.sdk.kaigi

import org.hyperledger.iroha.sdk.core.model.InstructionBox
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiWirePayloadEncoderV1
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder

/**
 * One builder per action that only typed calls have: media keys, payment for acknowledged
 * service, and removal of closed calls. They need the `iroha.kaigi.sessions.v1` addition.
 *
 * Creating, joining, leaving and ending a call keep their own instructions. These builders make
 * ledger instructions only; they do not carry media or establish media keys between peers.
 */
object KaigiSessionCallsV1 {
    /** Vouch for the signer's media key in one call. Every change starts a new roster epoch. */
    @JvmStatic
    fun setMediaKey(callId: KaigiInstructionUtils.CallId, mediaKey: KaigiMediaKeyIdV1): InstructionBox =
        changeMediaKey(callId, mediaKey.bytes())

    /** Withdraw the signer's media key, which ends the signer's part in media. */
    @JvmStatic
    fun withdrawMediaKey(callId: KaigiInstructionUtils.CallId): InstructionBox = changeMediaKey(callId, null)

    /** Set the price of the call. Only the host can, and only once. */
    @JvmStatic
    fun setTariff(callId: KaigiInstructionUtils.CallId, tariff: KaigiTariffV1): InstructionBox =
        instruction("SetKaigiTariffV1", "tariff.set", callId, tariff.payload())

    /**
     * Open a deposit of [amount] that pays for service in one call. The host can take at most
     * this amount, only at [tariff], and only for service that [voucherKey] acknowledges.
     *
     * The ledger refuses a deposit whose instance or tariff differs from the stored one, and one
     * that does not cover a minute.
     */
    @JvmStatic
    fun fundUsage(
        call: KaigiCallInstanceV1, tariff: KaigiTariffV1, voucherKey: KaigiVoucherKeyV1, amount: String,
    ): InstructionBox {
        if (KaigiTariffV1.quantity(amount) < KaigiTariffV1.quantity(tariff.pricePerMinute)) {
            throw invalidStatement("a first deposit must cover at least one minute")
        }
        return fund(call, tariff, voucherKey, amount)
    }

    /** Add any positive [amount] to the open deposit that names the same [voucherKey]. */
    @JvmStatic
    fun topUpUsage(
        call: KaigiCallInstanceV1, tariff: KaigiTariffV1, voucherKey: KaigiVoucherKeyV1, amount: String,
    ): InstructionBox {
        if (KaigiTariffV1.quantity(amount).signum() == 0) throw invalidStatement("the amount must be positive")
        return fund(call, tariff, voucherKey, amount)
    }

    /**
     * Claim payment with a member's newest voucher. The voucher must belong to this call and
     * verify under the public voucher key of the member's certified deposit.
     */
    @JvmStatic
    fun claimUsage(
        call: KaigiCallInstanceV1, voucher: KaigiUsageVoucherV1, voucherPublicKey: ByteArray,
    ): InstructionBox {
        if (voucher.body.networkId != call.networkId || !voucher.body.instance().contentEquals(call.instance())) {
            throw invalidStatement("the voucher belongs to another network or call instance")
        }
        voucher.verify(voucherPublicKey)
        return instruction(
            "ClaimKaigiUsageV1", "usage.claim", call.callId, KaigiWirePayloadEncoderV1.struct(*voucher.fields()),
        )
    }

    /**
     * Return the rest of a deposit to [payer], the member's original account, and close it. The
     * host can at any time; anyone can once the claim window has passed.
     */
    @JvmStatic
    fun refundUsage(callId: KaigiInstructionUtils.CallId, payer: String): InstructionBox =
        instruction("RefundKaigiUsageV1", "usage.refund", callId, KaigiWirePayloadEncoderV1.account(payer))

    /**
     * Remove a bounded part of a closed call. The ledger refuses this until seven days after the
     * call closed. Repeat until the call is gone.
     */
    @JvmStatic
    fun prune(callId: KaigiInstructionUtils.CallId): InstructionBox = instruction("PruneKaigiV1", "prune", callId)

    private fun changeMediaKey(callId: KaigiInstructionUtils.CallId, id: ByteArray?): InstructionBox =
        instruction("SetKaigiMediaKeyV1", "media_key.set", callId, KaigiWirePayloadEncoderV1.option(id))

    private fun fund(
        call: KaigiCallInstanceV1, tariff: KaigiTariffV1, voucherKey: KaigiVoucherKeyV1, amount: String,
    ): InstructionBox = instruction(
        "FundKaigiUsageV1", "usage.fund", call.callId, call.instance(), tariff.payload(),
        voucherKey.publicKey(),
        TransferWirePayloadEncoder.encodeQuantityPayload(amount),
    )

    private fun instruction(
        type: String, wire: String, callId: KaigiInstructionUtils.CallId, vararg fields: ByteArray,
    ): InstructionBox = InstructionBox.fromWirePayload(
        "iroha.kaigi.$wire.v1",
        KaigiWirePayloadEncoderV1.encodeTyped(
            "iroha_data_model::isi::kaigi_session::$type", KaigiWirePayloadEncoderV1.callId(callId), *fields,
        ),
    )
}
