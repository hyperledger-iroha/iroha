package org.hyperledger.iroha.sdk.kaigi

/**
 * The private opening of one participation.
 *
 * The same opening joins and leaves, or creates, bills and ends a call. Keep its exported
 * bytes under owner-only custody until the participation is over. They are the canonical
 * little-endian Pasta Fp encoding; native code refuses any other value and zero.
 */
class KaigiBlindingV1(blinding: ByteArray) : KaigiSecretV1(blinding, "blinding") {
    override fun toString(): String = "KaigiBlindingV1([REDACTED])"

    companion object {
        /** Sample a new opening from the operating system's random source. */
        @JvmStatic
        fun generate(): KaigiBlindingV1 {
            val sampled = KaigiProofNativeV1.call { generateBlinding() }
            return try {
                KaigiBlindingV1(sampled)
            } finally {
                sampled.fill(0)
            }
        }
    }
}
