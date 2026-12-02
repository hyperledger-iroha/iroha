package org.hyperledger.iroha.sdk.crypto

import java.security.SecureRandom

/** Standalone FIPS 204 ML-DSA-87 signer backed by the native implementation. */
class MlDsa87KeyPair private constructor(private val seed: ByteArray, private val publicBytes: ByteArray) {
    /** Raw 2,592-byte FIPS 204 verification key. */
    val publicKey: ByteArray get() = publicBytes.copyOf()

    /** Sign the exact message with fresh native hedging entropy. */
    fun sign(context: ByteArray, message: ByteArray): ByteArray {
        require(context.size <= 255) { "ML-DSA-87 context must be at most 255 bytes" }
        return nativeSign(seed, context, message)
    }

    companion object {
        private val random = SecureRandom()

        /** Generate a fresh private key with system entropy. */
        @JvmStatic fun generate(): MlDsa87KeyPair {
            val seed = ByteArray(32)
            try {
                random.nextBytes(seed)
                return fromFipsSeed(seed)
            } finally {
                seed.fill(0)
            }
        }

        /** Derive from an exact 32-byte FIPS 204 seed. */
        @JvmStatic fun fromFipsSeed(seed: ByteArray): MlDsa87KeyPair {
            require(seed.size == 32) { "ML-DSA-87 requires a 32-byte FIPS seed" }
            requireNativeBridge()
            val owned = seed.copyOf()
            val publicKey = try {
                nativePublicKeyFromFipsSeed(owned)
            } catch (error: Throwable) {
                owned.fill(0)
                throw error
            }
            return MlDsa87KeyPair(owned, publicKey)
        }

        /** Verify a detached signature with only its raw public key. */
        @JvmStatic fun verify(publicKey: ByteArray, context: ByteArray, message: ByteArray, signature: ByteArray): Boolean {
            require(publicKey.size == 2592 && publicKey.any { it != 0.toByte() }) { "Invalid ML-DSA-87 public key" }
            require(context.size <= 255) { "ML-DSA-87 context must be at most 255 bytes" }
            if (signature.size != 4627) return false
            requireNativeBridge()
            return nativeVerify(publicKey, context, message, signature)
        }

        private fun requireNativeBridge() {
            check(NativeSignerBridge.isNativeAvailable()) { "connect_norito_bridge is unavailable in this runtime" }
        }

        @JvmStatic private external fun nativePublicKeyFromFipsSeed(seed: ByteArray): ByteArray
        @JvmStatic private external fun nativeSign(seed: ByteArray, context: ByteArray, message: ByteArray): ByteArray
        @JvmStatic private external fun nativeVerify(
            publicKey: ByteArray, context: ByteArray, message: ByteArray, signature: ByteArray,
        ): Boolean
    }
}
