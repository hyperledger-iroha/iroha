package org.hyperledger.iroha.sdk.crypto

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import org.hyperledger.iroha.sdk.tx.MultisigSignature
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class NativeSignerBridgeSignatureAdmissionTest {
    @Test
    fun mldsaVerifyRejectsMalformedSignatureMaterial() {
        assertTrue(
            NativeSignerBridge.isNativeAvailable(),
            "connect_norito_bridge ABI 33 is required",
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
        val member = MultisigSignature.fromCurveId(16, publicKey, signature)
        assertEquals(11, member.algorithmTag)
        assertFailsWith<IllegalArgumentException> { MultisigSignature.fromCurveId(2, publicKey, signature) }
        assertFailsWith<IllegalArgumentException> { MultisigSignature.fromCurveId(16, publicKey.copyOf(1_952), signature) }
    }

}
