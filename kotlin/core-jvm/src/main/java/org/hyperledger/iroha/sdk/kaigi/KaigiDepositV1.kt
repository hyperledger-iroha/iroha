package org.hyperledger.iroha.sdk.kaigi

/**
 * A member's open deposit in a typed call. Vouchers for it name its [serial].
 *
 * [funded] and [paid] are canonical decimals: what the member paid in and what the host was paid
 * out. [claimedMs] is the service that the host was paid for, [meteredMs] the time in the call
 * before the current presence. [presentSinceMs] is set while the member is in the call and
 * [departedAtMs] once it has left. Unsigned values use the signed carrier of the same width.
 */
class KaigiDepositV1 private constructor(answer: KaigiAnswerV1) {
    @JvmField val serial: Long = answer.unsigned("serial", 64)
    private val voucherKey = answer.hex32("voucher_key")
    @JvmField val funded: String = answer.quantity("funded")
    @JvmField val paid: String = answer.quantity("paid")
    @JvmField val claimedMs: Long = answer.unsigned("claimed_ms", 64)
    @JvmField val meteredMs: Long = answer.unsigned("metered_ms", 64)
    @JvmField val presentSinceMs: Long? = answer.time("present_since_ms")
    @JvmField val departedAtMs: Long? = answer.time("departed_at_ms")

    /** Public half of the key that signs this deposit's vouchers. */
    fun voucherPublicKey(): ByteArray = voucherKey.copyOf()

    internal companion object {
        fun of(participation: KaigiAnswerV1): KaigiDepositV1? = participation.child(
            "deposit", "serial", "voucher_key", "funded", "paid",
            "claimed_ms", "metered_ms", "present_since_ms", "departed_at_ms",
        )?.read { KaigiDepositV1(this) }

        private fun KaigiAnswerV1.quantity(name: String): String =
            text(name).also { KaigiTariffV1.quantity(it) }

        private fun KaigiAnswerV1.time(name: String): Long? =
            optional(name)?.let { unsigned(name, 64) }
    }
}
