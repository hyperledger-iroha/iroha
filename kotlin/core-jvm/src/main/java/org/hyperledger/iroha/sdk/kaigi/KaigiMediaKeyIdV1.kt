package org.hyperledger.iroha.sdk.kaigi

/**
 * Identity of a member's media key: the hash of the complete public key.
 *
 * The media key signs media handshakes off the ledger. Name a fresh key for each call; it is not
 * an account key and can use any signature algorithm.
 */
class KaigiMediaKeyIdV1(id: ByteArray) {
    private val hash = markedHash(id, "media key ID")

    /** Exact 32 bytes of the hash. */
    fun bytes(): ByteArray = hash.copyOf()

    override fun equals(other: Any?): Boolean = other is KaigiMediaKeyIdV1 && hash.contentEquals(other.hash)

    override fun hashCode(): Int = hash.contentHashCode()

    companion object {
        /** Identify a public key given as its canonical multihash. */
        @JvmStatic
        fun of(publicKey: String): KaigiMediaKeyIdV1 =
            KaigiMediaKeyIdV1(KaigiProofNativeV1.call { mediaKeyId(publicKey.toByteArray(Charsets.UTF_8)) })
    }
}
