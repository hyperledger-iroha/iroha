package org.hyperledger.iroha.sdk.crypto

/** Structural admission checks for protocol ML-DSA public keys. */
object MlDsaPublicKeyAdmission {
    /** Canonical raw ML-DSA-65 public-key length. */
    const val PUBLIC_KEY_LENGTH: Int = 1_952

    /** Canonical raw ML-DSA-87 public-key length. */
    const val ML_DSA_87_PUBLIC_KEY_LENGTH: Int = 2_592

    /** Returns `true` only for exact-length, nonzero ML-DSA-65 public-key material. */
    @JvmStatic
    fun isValid(publicKey: ByteArray?): Boolean =
        hasShape(publicKey, PUBLIC_KEY_LENGTH)

    internal fun rejection(curveId: Int, publicKey: ByteArray): String? = when {
        curveId == 0x02 && !isValid(publicKey) ->
            "invalid ML-DSA-65 public key: expected $PUBLIC_KEY_LENGTH nonzero bytes"
        curveId == 0x10 && !hasShape(publicKey, ML_DSA_87_PUBLIC_KEY_LENGTH) ->
            "invalid ML-DSA-87 public key: expected $ML_DSA_87_PUBLIC_KEY_LENGTH nonzero bytes"
        else -> null
    }

    private fun hasShape(publicKey: ByteArray?, length: Int): Boolean =
        publicKey != null && publicKey.size == length && publicKey.any { it.toInt() != 0 }
}
