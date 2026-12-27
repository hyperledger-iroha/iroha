package org.hyperledger.iroha.sdk.kaigi

import org.hyperledger.iroha.sdk.tx.norito.NativeInstructionLayoutBridge

/** Kaigi entry points of the native bridge. Refusals arrive as [KaigiProofExceptionV1]. */
internal class KaigiProofNativeV1 private constructor() {
    companion object {
        private const val REVISION = 1

        // The layout bridge loads the library and checks its ABI version.
        private val available: Boolean = try {
            NativeInstructionLayoutBridge.isNativeAvailable() && revision() == REVISION
        } catch (_: UnsatisfiedLinkError) {
            false
        }

        fun <T> call(action: Companion.() -> T): T {
            if (!available) {
                throw KaigiProofExceptionV1(
                    KaigiProofErrorCodeV1.UNAVAILABLE,
                    "the loaded native bridge does not support Kaigi V1 calls",
                )
            }
            return action()
        }

        @JvmStatic external fun revision(): Int
        @JvmStatic external fun generateBlinding(): ByteArray
        @JvmStatic external fun verifyingKeyHashes(): ByteArray
        @JvmStatic external fun derive(statement: ByteArray, blinding: ByteArray): ByteArray
        @JvmStatic external fun prove(statement: ByteArray, blinding: ByteArray): ByteArray
        @JvmStatic external fun verify(statement: ByteArray, artifacts: ByteArray, verifyingKeyHash: ByteArray)
        @JvmStatic external fun mediaKeyId(publicKey: ByteArray): ByteArray
        @JvmStatic external fun voucherPublicKey(seed: ByteArray): ByteArray
        @JvmStatic external fun voucherDigest(body: ByteArray): ByteArray
        @JvmStatic external fun signVoucher(body: ByteArray, seed: ByteArray): ByteArray
        @JvmStatic external fun verifyVoucher(voucher: ByteArray, voucherPublicKey: ByteArray)
    }
}
