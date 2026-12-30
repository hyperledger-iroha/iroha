package org.hyperledger.iroha.sdk.crypto

import java.io.File
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.address.AccountAddressException
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.AuthorityWitnessMember
import org.hyperledger.iroha.sdk.tx.MultisigSignature
import org.hyperledger.iroha.sdk.tx.MultisigSignatures
import org.hyperledger.iroha.sdk.tx.SignedTransaction

class NativeSignerBridgeSignatureAdmissionTest {
    @Test
    fun aigisSm3UsesItsOwnWireTagAndVerifier() {
        val algorithm = SigningAlgorithm.fromAlgorithmName("aigis-sig2-sm3")
        assertEquals(12, algorithm.bridgeCode)
        val (secret, public) = NativeSignerBridge.keypairFromSeed(algorithm, ByteArray(32) { 31 })
        val message = "Aigis account".toByteArray()
        val proof = NativeSignerBridge.signDetached(algorithm, secret, message)
        assertEquals(32, secret.size)
        assertEquals(1312, public.size)
        assertEquals(2445, proof.size)
        assertTrue(SignatureAdmission.isValidForCurveId(17, proof))
        assertTrue(NativeSignerBridge.verifyDetached(algorithm, public, message, proof))
        assertFalse(NativeSignerBridge.verifyDetached(algorithm, public, byteArrayOf(0), proof))

        val vector = generateSequence(File(".").canonicalFile) { it.parentFile }
            .map { File(it, "crates/iroha_aigis/tests/fixtures/empty-context.bin") }
            .first(File::isFile)
            .readBytes()
        val referenceMessage = "Iroha Aigis-Sig2 SM3".toByteArray(Charsets.US_ASCII)
        val rawSeed = ByteArray(32) { it.toByte() }
        val referencePublic = vector.copyOfRange(0, 1_312)
        val referenceSignature = vector.copyOfRange(1_312, vector.size)
        assertContentEquals(referencePublic, NativeSignerBridge.publicKeyFromPrivate(algorithm, rawSeed))
        assertContentEquals(referenceSignature, NativeSignerBridge.signDetached(algorithm, rawSeed, referenceMessage))
        assertTrue(NativeSignerBridge.verifyDetached(algorithm, referencePublic, referenceMessage, referenceSignature))
    }

    @Test
    fun mldsaVerifyRejectsMalformedSignatureMaterial() {
        assertTrue(
            NativeSignerBridge.isNativeAvailable(),
            "connect_norito_bridge ABI 34 is required",
        )

        val seed = ByteArray(32) { 0x44.toByte() }
        val (privateKey, publicKey) =
            NativeSignerBridge.keypairFromSeed(SigningAlgorithm.ML_DSA, seed)
        val message = IrohaHash.prehash("kotlin-ml-dsa-signature-admission".toByteArray())
        val signature = NativeSignerBridge.signDetached(SigningAlgorithm.ML_DSA, privateKey, message)

        assertTrue(
            NativeSignerBridge.verifyDetached(SigningAlgorithm.ML_DSA, publicKey, message, signature),
            "valid ML-DSA signature must verify",
        )

        val malformed = listOf(
            "short" to signature.copyOf(signature.size - 1),
            "overlong" to (signature + 0x42.toByte()),
            "all-zero" to ByteArray(signature.size),
        )
        for ((label, candidate) in malformed) {
            assertFalse(
                NativeSignerBridge.verifyDetached(SigningAlgorithm.ML_DSA, publicKey, message, candidate),
                "$label ML-DSA signature must not verify",
            )
        }
    }
    @Test
    fun mldsa87UsesItsNativeKeyTypeAndRejectsCrossSuiteProofs() {
        assertTrue(NativeSignerBridge.isNativeAvailable(), "matching connect_norito_bridge is required")
        val algorithm = SigningAlgorithm.ML_DSA_87
        val seed = ByteArray(32) { 0x42 }
        val pair = NativeSigningKeyMaterial.fromSeed(algorithm, seed)
        val signer = NativeSigningSigner(algorithm, pair.private as NativeSigningPrivateKey, pair.public as NativeSigningPublicKey)
        val message = "ml-dsa-87 transaction signing".toByteArray()
        val signature = signer.sign(message)
        val digest = IrohaHash.prehash(message)
        val publicKey = signer.publicKey()
        assertEquals(2_592, publicKey.size)
        assertEquals(4_896, pair.private.encoded.size)
        assertEquals(4_627, signature.size)
        assertTrue(NativeSignerBridge.verifyDetached(algorithm, publicKey, digest, signature))
        assertFalse(SignatureAdmission.isValid(SigningAlgorithm.ML_DSA, signature))
        assertFalse(SignatureAdmission.isValidForCurveId(16, signature.copyOf(3_309)))
        assertFalse(SignatureAdmission.isValidForCurveId(16, ByteArray(4_627)))
        assertFalse(NativeSignerBridge.verifyDetached(algorithm, publicKey, IrohaHash.prehash(seed), signature))
        // A bundle entry is checked against its witness member's algorithm (wire tag 11).
        assertEquals(11, SigningAlgorithm.ML_DSA_87.bridgeCode)
        multisigTransaction(SigningAlgorithm.ML_DSA_87, publicKey, signature)
        assertFailsWith<IllegalArgumentException> { multisigTransaction(SigningAlgorithm.ML_DSA, publicKey, signature) }
        assertFailsWith<AccountAddressException> { witness(SigningAlgorithm.ML_DSA_87, publicKey.copyOf(1_952)).account() }
    }

    private fun witness(algorithm: SigningAlgorithm, key: ByteArray): AuthorityWitness =
        AuthorityWitness.multisig(1, 1, listOf(AuthorityWitnessMember(algorithm, key, 1)))

    private fun multisigTransaction(algorithm: SigningAlgorithm, key: ByteArray, signature: ByteArray): SignedTransaction =
        SignedTransaction.builder()
            .setEncodedPayload(byteArrayOf(0))
            .setSignature(signature)
            .setAuthorityWitness(witness(algorithm, key))
            .setSchemaName("iroha.test.SignedTransaction")
            .setMultisigSignatures(MultisigSignatures.of(MultisigSignature(0, signature)))
            .build()

}
