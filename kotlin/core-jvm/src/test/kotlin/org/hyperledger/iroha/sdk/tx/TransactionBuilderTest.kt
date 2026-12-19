package org.hyperledger.iroha.sdk.tx

import org.hyperledger.iroha.sdk.testing.RetiredTransactionWire
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload
import org.hyperledger.iroha.sdk.core.model.Executable
import org.hyperledger.iroha.sdk.core.model.FeePaymentIntent
import org.hyperledger.iroha.sdk.core.model.JsonValue
import org.hyperledger.iroha.sdk.core.model.TransactionPayload
import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKeyAdmission
import org.hyperledger.iroha.sdk.crypto.Signer
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.crypto.SigningException
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.testing.TestNetworkIds
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter
import org.hyperledger.iroha.sdk.tx.norito.NoritoException
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class TransactionBuilderTest {

    @Test
    fun `public builder signs the caller's canonical nine-field payload unchanged`() {
        val codec = NoritoJavaCodecAdapter(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        val payload = payload(metadata = mapOf("channel" to JsonValue.string("sdk-test")))
        val directBytes = codec.encodeTransaction(payload)
        assertEquals(payload, codec.decodeTransaction(directBytes))
        val signer = CapturingSigner()
        val signed = TransactionBuilder(codec).encodeAndSign(payload, signer)
        val decoded = codec.decodeTransaction(signed.encodedPayload())
        NoritoJavaCodecAdapter.validateCanonicalTransactionPayload(
            signed.encodedPayload(),
        )

        assertEquals(JsonValue.string("sdk-test"), decoded.metadata["channel"])
        assertContentEquals(directBytes, signed.encodedPayload())
        assertContentEquals(signed.encodedPayload(), signer.lastMessage)
    }

    @Test
    fun `canonical payload rejects every retired admission slot`() {
        val codec = NoritoJavaCodecAdapter(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        val payload = payload(metadata = mapOf("channel" to JsonValue.string("sdk-test")))
        val canonical = codec.encodeTransaction(payload)
        NoritoJavaCodecAdapter.validateCanonicalTransactionPayload(canonical)
        assertEquals(payload, codec.decodeTransaction(canonical))
        for (tag in listOf(0, 1, 2)) {
            val retired = RetiredTransactionWire.insertAdmissionSlot(canonical, tag)
            assertFailsWith<NoritoException>("retired slot $tag") {
                NoritoJavaCodecAdapter.validateCanonicalTransactionPayload(retired)
            }
            assertFailsWith<NoritoException>("retired codec slot $tag") {
                codec.decodeTransaction(retired)
            }
        }
    }

    @Test
    fun `public builder rejects malformed fixed-shape signer output`() {
        val codec = NoritoJavaCodecAdapter(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        val builder = TransactionBuilder(codec)
        val payload = payload(metadata = emptyMap())
        val invalidMlDsaSignatures = listOf(
            "1 byte" to nonzeroBytes(1),
            "64 bytes" to nonzeroBytes(64),
            "3308 bytes" to nonzeroBytes(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH - 1),
            "3310 bytes" to nonzeroBytes(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH + 1),
            "all-zero" to ByteArray(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH),
        )
        val mlDsaPayload = payload(metadata = emptyMap(), authority = mlDsaAuthority())
        for ((name, signature) in invalidMlDsaSignatures) {
            val error = assertFailsWith<SigningException>(name) {
                builder.encodeAndSign(mlDsaPayload, CapturingSigner(signature, "ML-DSA-65", ML_DSA_KEY))
            }
            assertTrue(error.message.orEmpty().contains("malformed signature"), name)
        }

        for ((name, signature) in listOf(
            "short Ed25519" to nonzeroBytes(SignatureAdmission.ED25519_SIGNATURE_LENGTH - 1),
            "all-zero Ed25519" to ByteArray(SignatureAdmission.ED25519_SIGNATURE_LENGTH),
        )) {
            assertFailsWith<SigningException>(name) {
                builder.encodeAndSign(payload, CapturingSigner(signature, "Ed25519"))
            }
        }

        val validMlDsaSignature = nonzeroBytes(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH)
        val signed = builder.encodeAndSign(
            mlDsaPayload,
            CapturingSigner(validMlDsaSignature, "ML-DSA-65", ML_DSA_KEY),
        )
        assertContentEquals(validMlDsaSignature, signed.signature())
        assertEquals(AuthorityWitness.single(SigningAlgorithm.ML_DSA, ML_DSA_KEY), signed.authorityWitness())
    }

    @Test
    fun `public builder attaches the signer key as the authority witness`() {
        val codec = NoritoJavaCodecAdapter(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        val signed = TransactionBuilder(codec).encodeAndSign(payload(metadata = emptyMap()), CapturingSigner())
        assertEquals(AuthorityWitness.single(SigningAlgorithm.ED25519, ED25519_KEY), signed.authorityWitness())
        assertFalse(signed.multisigSignatures().isPresent)
    }

    @Test
    fun `public builder refuses a signer key that does not bind the authority`() {
        // `specs/account_id_commitment.md` sections 5.1 and 5.2: the key must build the authority.
        val codec = NoritoJavaCodecAdapter(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        val builder = TransactionBuilder(codec)
        val payload = payload(metadata = emptyMap())
        val refusals = listOf(
            "another Ed25519 key" to CapturingSigner(publicKey = TestEd25519Keys.publicKey(0x42)),
            "the same bytes under another algorithm" to CapturingSigner(
                nonzeroBytes(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH),
                "ML-DSA-65",
                ED25519_KEY,
            ),
        )
        for ((name, signer) in refusals) {
            val error = assertFailsWith<SigningException>(name) { builder.encodeAndSign(payload, signer) }
            assertEquals("Signer key does not bind the transaction authority", error.message, name)
            assertContentEquals(byteArrayOf(), signer.lastMessage, "$name: nothing is signed")
        }
        val missingKey = CapturingSigner(publicKey = byteArrayOf())
        val missingKeyError = assertFailsWith<SigningException> { builder.encodeAndSign(payload, missingKey) }
        assertEquals("Signer returned no public key", missingKeyError.message)
        assertContentEquals(byteArrayOf(), missingKey.lastMessage, "no key: nothing is signed")
        val multisigAuthority = AccountAddress.fromMultisigPolicy(
            MultisigPolicyPayload.of(1, 1, listOf(MultisigMemberPayload(0x01, 1, ED25519_KEY))),
        ).toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)
        assertFailsWith<SigningException>("a multisig authority") {
            builder.encodeAndSign(payload(metadata = emptyMap(), authority = multisigAuthority), CapturingSigner())
        }
    }

    private fun payload(
        metadata: Map<String, JsonValue>,
        authority: String = AccountAddress
            .fromAccount(ED25519_KEY, "ed25519")
            .toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT),
    ): TransactionPayload = TransactionPayload(
        networkId = TestNetworkIds.canonical(),
        authority = authority,
        creationTimeMs = 1_736_000_000_000,
        executable = Executable.instructions(emptyList()),
        feePayment = FeePaymentIntent.authority(emptyList()),

        metadata = metadata,
    )

    private fun mlDsaAuthority(): String =
        AccountAddress.fromAccount(ML_DSA_KEY, "ml-dsa").toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)

    private class CapturingSigner(
        private val signature: ByteArray = nonzeroBytes(SignatureAdmission.ED25519_SIGNATURE_LENGTH),
        private val algorithmName: String = "Ed25519",
        private val publicKey: ByteArray = ED25519_KEY,
    ) : Signer {
        var lastMessage: ByteArray = byteArrayOf()
            private set

        override fun sign(message: ByteArray): ByteArray {
            lastMessage = message.copyOf()
            return signature.copyOf()
        }

        override fun publicKey(): ByteArray = publicKey.copyOf()

        override fun algorithm(): String = algorithmName
    }

    companion object {
        private val ED25519_KEY: ByteArray = TestEd25519Keys.publicKey(0x41)

        /** A key of ML-DSA-65's admitted shape (`MlDsa65KeyShapeTest`). */
        private val ML_DSA_KEY: ByteArray = ByteArray(MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH) { 0x65 }

        private fun nonzeroBytes(length: Int): ByteArray =
            ByteArray(length) { ((it % 251) + 1).toByte() }
    }
}
