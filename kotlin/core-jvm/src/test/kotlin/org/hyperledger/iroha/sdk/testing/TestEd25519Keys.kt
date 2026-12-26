package org.hyperledger.iroha.sdk.testing

import org.bouncycastle.crypto.params.Ed25519PrivateKeyParameters
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.tx.AuthorityWitness

/** Deterministic valid Ed25519 keys for SDK tests that do not exercise key admission. */
object TestEd25519Keys {
    /** Derives a valid public key from a 32-byte seed filled with [seedByte]. */
    @JvmStatic
    fun publicKey(seedByte: Int): ByteArray {
        val seed = ByteArray(32) { seedByte.toByte() }
        return Ed25519PrivateKeyParameters(seed, 0).generatePublicKey().encoded
    }

    /** The single-key authority witness of [publicKey] for [seedByte]. */
    @JvmStatic
    fun witness(seedByte: Int): AuthorityWitness =
        AuthorityWitness.single(SigningAlgorithm.ED25519, publicKey(seedByte))

    /**
     * The canonical 32-byte key of a JCA Ed25519 [publicKey]: its X.509 encoding without the
     * 12-byte SubjectPublicKeyInfo prefix. This is the key a canonical request names in
     * `X-Iroha-Public-Key`.
     */
    @JvmStatic
    fun rawPublicKey(publicKey: java.security.PublicKey): ByteArray {
        val encoded = publicKey.encoded
        check(encoded.size == 44) { "expected a 44-byte Ed25519 SubjectPublicKeyInfo" }
        return encoded.copyOfRange(12, encoded.size)
    }

    /** Derives a valid public key and returns its canonical lowercase hex encoding. */
    @JvmStatic
    fun publicKeyHex(seedByte: Int): String =
        publicKey(seedByte).joinToString(separator = "") { byte ->
            val value = byte.toInt() and 0xFF
            "0123456789abcdef"[value ushr 4].toString() +
                "0123456789abcdef"[value and 0x0F]
        }
}
