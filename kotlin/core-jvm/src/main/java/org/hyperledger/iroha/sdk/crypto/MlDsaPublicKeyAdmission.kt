package org.hyperledger.iroha.sdk.crypto

/** Structural admission checks for protocol ML-DSA public keys. */
object MlDsaPublicKeyAdmission {
    /** Canonical raw ML-DSA-65 public-key length. */
    const val PUBLIC_KEY_LENGTH: Int = 1_952

    /** Canonical raw ML-DSA-87 public-key length. */
    const val ML_DSA_87_PUBLIC_KEY_LENGTH: Int = 2_592

    private const val ML_DSA_65_PEER_ID_PREFIX = "ml-dsa:"

    /** Multicodec `0xee` and the 1952-byte payload length as lowercase LEB128 hex. */
    private const val ML_DSA_65_PEER_ID_HEADER = "ee01a00f"

    /** Returns `true` only for exact-length, nonzero ML-DSA-65 public-key material. */
    @JvmStatic
    fun isValid(publicKey: ByteArray?): Boolean =
        hasShape(publicKey, PUBLIC_KEY_LENGTH)

    /**
     * Returns `true` only for a canonical ML-DSA-65 public-key (PeerId) literal: the multihash
     * header in lowercase hex, then nonzero 1952-byte key material in uppercase hex, optionally
     * behind the `ml-dsa:` algorithm prefix (`crates/iroha_crypto/src/multihash.rs`). This is a
     * pure syntax check that needs no native bridge; ML-DSA keys have no subgroup to check.
     */
    @JvmStatic
    fun isCanonicalMlDsa65PeerId(value: String): Boolean {
        val start = if (value.startsWith(ML_DSA_65_PEER_ID_PREFIX)) ML_DSA_65_PEER_ID_PREFIX.length else 0
        if (value.length - start != ML_DSA_65_PEER_ID_HEADER.length + 2 * PUBLIC_KEY_LENGTH ||
            !value.startsWith(ML_DSA_65_PEER_ID_HEADER, start)
        ) {
            return false
        }
        var nonzero = false
        for (index in start + ML_DSA_65_PEER_ID_HEADER.length until value.length) {
            when (value[index]) {
                '0' -> Unit
                in '1'..'9', in 'A'..'F' -> nonzero = true
                else -> return false
            }
        }
        return nonzero
    }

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
