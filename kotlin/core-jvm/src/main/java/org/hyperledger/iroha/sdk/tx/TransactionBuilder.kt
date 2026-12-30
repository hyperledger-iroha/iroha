package org.hyperledger.iroha.sdk.tx

import org.hyperledger.iroha.sdk.address.AccountAddressException
import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.crypto.decodeEd25519Spki
import org.hyperledger.iroha.sdk.crypto.SigningException
import org.hyperledger.iroha.sdk.crypto.Signer
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.core.model.TransactionPayload
import org.hyperledger.iroha.sdk.tx.norito.NoritoCodecAdapter
import org.hyperledger.iroha.sdk.tx.norito.NoritoException

/**
 * Encodes transaction payloads via Norito, signs them and attaches the signer's single-key
 * authority witness (`specs/account_id_commitment.md` section 5.2). As Rust
 * `TransactionBuilder::try_sign`, a signer whose key does not bind the payload's authority is
 * refused before anything is signed.
 */
class TransactionBuilder(
    private val codecAdapter: NoritoCodecAdapter,
) {

    /**
     * Encodes the payload for public Torii submission and signs it using the provided signer.
     *
     * The caller selects the signature-bound admission intent. Ordinary is the
     * default for direct single-route work. An explicitly selected intent is
     * retained in the signed bytes; current Torii ingress rejects unsupported
     * multi-route admission before acknowledging custody.
     */
    @Throws(NoritoException::class, SigningException::class)
    fun encodeAndSign(payload: TransactionPayload, signer: Signer): SignedTransaction =
        encodeAndSignInternal(payload, signer, null)

    /** Encodes a public-submission payload and signs it using the provided signer with a key alias. */
    @Throws(NoritoException::class, SigningException::class)
    fun encodeAndSign(payload: TransactionPayload, signer: Signer, alias: String): SignedTransaction =
        encodeAndSignInternal(payload, signer, alias)

    private fun encodeAndSignInternal(
        payload: TransactionPayload,
        signer: Signer,
        alias: String?,
    ): SignedTransaction {
        // The payload is admitted before the signer is asked for anything.
        val encoded = codecAdapter.encodeTransaction(payload)
        val algorithm = try {
            SigningAlgorithm.fromAlgorithmName(signer.algorithm())
        } catch (error: IllegalArgumentException) {
            throw SigningException("Unsupported signer algorithm", error)
        }
        val witness = singleSignerWitness(payload.authority, algorithm, signer.publicKey())
        val signature = signer.sign(encoded)
        if (!SignatureAdmission.isValid(algorithm, signature)) {
            val expectedLength = when (algorithm) {
                SigningAlgorithm.ED25519 -> SignatureAdmission.ED25519_SIGNATURE_LENGTH
                SigningAlgorithm.ML_DSA -> SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH
                SigningAlgorithm.ML_DSA_87 -> SignatureAdmission.ML_DSA_87_SIGNATURE_LENGTH
                SigningAlgorithm.AIGIS_SIG2_SM3 -> SignatureAdmission.AIGIS_SIG2_SIGNATURE_LENGTH
                else -> throw SigningException("${algorithm.providerName} signer returned no signature")
            }
            throw SigningException(
                "${algorithm.providerName} signer returned a malformed signature; expected $expectedLength nonzero bytes",
            )
        }
        return SignedTransaction.builder()
            .setEncodedPayload(encoded)
            .setSignature(signature)
            .setAuthorityWitness(witness)
            .setSchemaName(codecAdapter.schemaName())
            .setKeyAlias(alias)
            .setBlsPublicKey(signer.blsPublicKey())
            .build()
    }

}

/** Binds a signer to the payload before signing, including JCA providers exposing Ed25519 SPKI. */
@Throws(SigningException::class)
fun singleSignerWitness(authority: String, algorithm: SigningAlgorithm, publicKey: ByteArray?): AuthorityWitness {
    if (publicKey == null || publicKey.isEmpty()) throw SigningException("Signer returned no public key")
    val raw = if (algorithm == SigningAlgorithm.ED25519 && publicKey.size != 32) {
        try {
            decodeEd25519Spki(publicKey)
        } catch (error: IllegalArgumentException) {
            throw SigningException("Malformed Ed25519 signer public key", error)
        }
    } else {
        publicKey
    }
    val witness = AuthorityWitness.single(algorithm, raw)
    val account = try {
        AccountIdCodec.parse(authority, null)
    } catch (error: AccountAddressException) {
        throw SigningException("Transaction authority is not a canonical account id", error)
    } catch (error: IllegalArgumentException) {
        throw SigningException("Transaction authority is not a canonical account id", error)
    }
    if (!witness.binds(account)) throw SigningException("Signer key does not bind the transaction authority")
    return witness
}
