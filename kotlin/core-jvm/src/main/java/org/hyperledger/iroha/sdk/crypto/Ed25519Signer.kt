package org.hyperledger.iroha.sdk.crypto

import java.security.GeneralSecurityException
import java.security.PrivateKey
import java.security.PublicKey
import java.security.Signature

private val ED25519_SPKI_PREFIX = byteArrayOf(
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
)
private const val ED25519_PUBLIC_KEY_LENGTH = 32

/**
 * Ed25519 signer that relies on the JCA provider available on the runtime.
 *
 * Implements Iroha's signing convention: the payload is pre-hashed with Blake2b-256 and the
 * least-significant bit is set to `1` before signing.
 *
 * [jcaPublicKey] must encode an Ed25519 key as the canonical X.509 SubjectPublicKeyInfo
 * (`302a300506032b6570032100` followed by the 32 key bytes); [publicKey] returns the raw key.
 */
class Ed25519Signer(
    private val privateKey: PrivateKey,
    @JvmField val jcaPublicKey: PublicKey,
) : Signer {

    private val rawPublicKey: ByteArray = rawEd25519PublicKey(jcaPublicKey)

    @Throws(SigningException::class)
    override fun sign(message: ByteArray): ByteArray {
        try {
            val prehashed = IrohaHash.prehash(message)
            val signature = Signature.getInstance("Ed25519")
            signature.initSign(privateKey)
            signature.update(prehashed)
            return signature.sign()
        } catch (ex: GeneralSecurityException) {
            throw SigningException("Ed25519 signing failed", ex)
        }
    }

    /** Returns the raw 32-byte Ed25519 public key, not the provider's SPKI encoding. */
    override fun publicKey(): ByteArray = rawPublicKey.copyOf()

    override fun algorithm(): String = "Ed25519"
}

private fun rawEd25519PublicKey(publicKey: PublicKey): ByteArray = decodeEd25519Spki(publicKey.encoded)

/** Extracts the raw key from a provider's canonical Ed25519 SubjectPublicKeyInfo. */
internal fun decodeEd25519Spki(encoded: ByteArray?): ByteArray {
    require(
        encoded != null &&
            encoded.size == ED25519_SPKI_PREFIX.size + ED25519_PUBLIC_KEY_LENGTH &&
            encoded.copyOf(ED25519_SPKI_PREFIX.size).contentEquals(ED25519_SPKI_PREFIX),
    ) { "Ed25519 signer requires a public key encoded as a canonical Ed25519 SubjectPublicKeyInfo" }
    return encoded.copyOfRange(ED25519_SPKI_PREFIX.size, encoded.size)
}
