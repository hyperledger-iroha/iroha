package org.hyperledger.iroha.sdk.client.queue

import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.AuthorityWitnessMember
import org.hyperledger.iroha.sdk.tx.MultisigSignature
import org.hyperledger.iroha.sdk.tx.MultisigSignatures
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import org.hyperledger.iroha.sdk.tx.norito.NoritoException
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/** The retry-queue record keeps the authority witness of the transaction it retries. */
class PendingTransactionRecordCodecTest {
    @Test
    fun aSingleKeyRecordKeepsItsWitness() {
        val transaction = SignedTransaction.builder()
            .setEncodedPayload(byteArrayOf(1, 2, 3))
            .setSignature(ByteArray(64) { 0x24 })
            .setAuthorityWitness(TestEd25519Keys.witness(0x41))
            .setSchemaName("iroha.test.SignedTransaction")
            .setKeyAlias("alias")
            .build()
        val decoded = PendingTransactionRecordCodec.decode(PendingTransactionRecordCodec.encode(transaction))
        assertEquals(transaction.authorityWitness(), decoded.authorityWitness())
        assertContentEquals(transaction.encodedPayload(), decoded.encodedPayload())
        assertContentEquals(transaction.signature(), decoded.signature())
        assertEquals("alias", decoded.keyAlias().orElse(null))
    }

    @Test
    fun aMultisigRecordIsRefused() {
        val signature = ByteArray(64) { 0x24 }
        val transaction = SignedTransaction.builder()
            .setEncodedPayload(byteArrayOf(1, 2, 3))
            .setSignature(signature)
            .setAuthorityWitness(
                AuthorityWitness.multisig(
                    1,
                    1,
                    listOf(AuthorityWitnessMember(SigningAlgorithm.ED25519, TestEd25519Keys.publicKey(0x41), 1)),
                ),
            )
            .setSchemaName("iroha.test.SignedTransaction")
            .setMultisigSignatures(MultisigSignatures.of(MultisigSignature(0, signature)))
            .build()
        assertFailsWith<NoritoException> { PendingTransactionRecordCodec.encode(transaction) }
    }
}
