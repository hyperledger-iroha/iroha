// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline

import java.security.MessageDigest
import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKeyAdmission
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm

/**
 * Both peer and issuer signatures use pure ML-DSA-65 with the default empty context.
 * Only the native bridge verifies them. A runtime without it throws [IllegalStateException].
 */
internal fun verifySpartanPqSignatureV1(key: ByteArray, signature: ByteArray, digest: () -> ByteArray) {
    require(signature.size == SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH) {
        "Expected a raw ML-DSA-65 signature"
    }
    val original = signature.copyOf()
    val message = digest()
    require(NativeSignerBridge.verifyDetached(SigningAlgorithm.ML_DSA, key, message, original)) {
        "Spartan ML-DSA-65 signature rejected"
    }
}

/**
 * A current Spartan credential and raw ML-DSA-65 public key from an independently trusted binding.
 * The caller authenticates enrollment, key provenance and freshness before construction. Never
 * establish a pin from a peer's message. These checks only validate the shape of the inputs.
 */
class IrohaPeerSpartanPqPinV1(credential: ByteArray, publicKey: ByteArray) {
    private val original: ByteArray
    private val key: ByteArray

    init {
        require(credential.size == 596 && publicKey.size == MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH) {
            "Expected a 596-byte Spartan credential and a raw ML-DSA-65 public key"
        }
        original = credential.copyOf()
        key = publicKey.copyOf()
        require(original[0].toInt() == 1 && original[1].toInt() == 0) { "Wrong credential version" }
        // Scheme, asset, wallet and account commitment occupy four consecutive 32-byte fields.
        for (offset in 2 until 130 step 32) {
            require((offset until offset + 32).any { original[it].toInt() != 0 }) {
                "Missing Spartan credential identity"
            }
        }
        KagemushaP256Codec.requireUncompressedPublicKey(original.copyOfRange(130, 195))
        require((532 until 596).any { original[it].toInt() != 0 }) { "Unsigned Spartan credential" }
        require(MlDsaPublicKeyAdmission.isValid(key)) { "Invalid ML-DSA-65 public key" }
    }

    /** Exact 532-byte credential body and 64-byte signature. */
    fun credential(): ByteArray = original.copyOf()

    /** Raw ML-DSA-65 verification key without an SPKI wrapper. */
    fun publicKey(): ByteArray = key.copyOf()

    override fun toString() = "IrohaPeerSpartanPqPinV1(originals=[REDACTED])"
}

/**
 * Detached authentication for exact, uncompressed Spartan IPM1 originals. Each exchange verifies
 * the Request, then the Payment, then the CreditStatus separately. The open Request is independent
 * of the eventual payer. Both later stages bind both pins and all preceding message bytes.
 * Each stage binds the parameters, current policy and issuer from the same [authority] that
 * verified both pins. A change to any of them requires fresh endorsements.
 *
 * A valid signature conveys no monetary proof authority. The installed native wallet must still
 * verify the original messages, issuer, P-256 signatures, linked proofs, custody and credit state.
 */
class IrohaPeerSpartanPqV1(
    authority: IrohaPeerSpartanPqAuthorityV1,
    receiver: IrohaPeerSpartanPqPinV1,
    payer: IrohaPeerSpartanPqPinV1,
) {
    private val parameters = authority.parameterId()
    private val policy = authority.policyDigest()
    private val issuerDigest = sha384(authority.issuerKey())
    private val receiverCredential = receiver.credential()
    private val payerCredential = payer.credential()
    private val receiverKey = receiver.publicKey()
    private val payerKey = payer.publicKey()

    init {
        require((0 until 66).all { payerCredential[it] == receiverCredential[it] }) {
            "Spartan scheme or asset mismatch"
        }
        require((66 until 98).any { payerCredential[it] != receiverCredential[it] }) {
            "Distinct wallets required"
        }
        require((130 until 195).any { payerCredential[it] != receiverCredential[it] }) {
            "Distinct payment keys required"
        }
        require(!payerKey.contentEquals(receiverKey)) { "Distinct ML-DSA-65 keys required" }
    }

    /**
     * The exact 48 bytes to sign using pure ML-DSA-65 with empty context. Do not prehash again.
     * Omitted transcript slots contain 48 zero bytes, never the hash of an empty input.
     */
    @JvmOverloads
    fun digest(
        request: IrohaPeerWireMessageV1,
        payment: IrohaPeerWireMessageV1? = null,
        status: IrohaPeerWireMessageV1? = null,
    ): ByteArray {
        require(status == null || payment != null) { "CreditStatus requires the original Payment" }
        val stage = when {
            status != null -> 3
            payment != null -> 2
            else -> 1
        }
        val requestHash = messageHash(request, IrohaPeerPayloadKind.REQUEST)
        val quote = IrohaPeerSpartanOpenRequestV3(request.canonicalPayload.bytes)
        require(quote.receiverCredential().contentEquals(receiverCredential)) {
            "Request differs from the pinned receiver credential"
        }
        val hash = MessageDigest.getInstance("SHA-384")
        hash.update(DOMAIN)
        hash.update(stage.toByte())
        hash.update(parameters)
        hash.update(policy)
        hash.update(issuerDigest)
        hash.update(sha384(receiverCredential))
        hash.update(sha384(receiverKey))
        hash.update(if (payment != null) sha384(payerCredential) else ABSENT)
        hash.update(if (payment != null) sha384(payerKey) else ABSENT)
        hash.update(requestHash)
        hash.update(payment?.let { messageHash(it, IrohaPeerPayloadKind.PAYMENT) } ?: ABSENT)
        hash.update(status?.let { messageHash(it, IrohaPeerPayloadKind.CREDITED) } ?: ABSENT)
        return hash.digest()
    }

    /**
     * Verify the current stage's detached signature using the pinned role only.
     * Throws [IllegalArgumentException] on a malformed transcript or rejected signature, and
     * [IllegalStateException] when the native bridge that verifies it is not installed.
     */
    @JvmOverloads
    fun verify(
        signature: ByteArray,
        request: IrohaPeerWireMessageV1,
        payment: IrohaPeerWireMessageV1? = null,
        status: IrohaPeerWireMessageV1? = null,
    ) {
        val key = if (payment != null && status == null) payerKey else receiverKey
        verifySpartanPqSignatureV1(key, signature) { digest(request, payment, status) }
    }

    /**
     * Match both wallet and account identities in a native-verified completed Request.
     * Native separately binds the original open Request and verifies all terms and signatures.
     */
    fun requireCompletedRequest(original: ByteArray) {
        require(original.size == 482) { "Expected the complete 482-byte Request" }
        val request = original.copyOf()
        require((0 until 130).all { request[it] == payerCredential[it] } &&
            (130 until 194).all { request[it] == receiverCredential[it - 64] }) {
            "Completed Request differs from the pinned Spartan identities"
        }
    }

    override fun toString() = "IrohaPeerSpartanPqV1(originals=[REDACTED])"

    private companion object {
        val DOMAIN = "IROHA-KAGEMUSHA-SPARTAN-PQ-V1\u0000".toByteArray(Charsets.US_ASCII)
        val ABSENT = ByteArray(48)

        fun sha384(bytes: ByteArray): ByteArray = MessageDigest.getInstance("SHA-384").digest(bytes)

        fun messageHash(message: IrohaPeerWireMessageV1, kind: IrohaPeerPayloadKind): ByteArray {
            val payload = message.canonicalPayload
            require(payload.profile == IrohaPeerPayloadProfile.KAGEMUSHA_SPARTAN_PAYMENT_V3 &&
                payload.schemaVersion == 3 && payload.kind == kind &&
                message.encoding == IrohaPeerContentEncodingV1.NONE) {
                "Expected an uncompressed Spartan v3 ${kind.name}"
            }
            return sha384(message.encode())
        }
    }
}
