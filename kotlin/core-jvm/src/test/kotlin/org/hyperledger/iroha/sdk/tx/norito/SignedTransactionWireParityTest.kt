package org.hyperledger.iroha.sdk.tx.norito

import java.util.Base64
import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.norito.WireLayout
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/**
 * Compact and dense signed Rust transactions and deliberately malformed variants. Ed25519
 * seeds 0x81 and 0x82 repeated 32 times have weights 1 and 2 in the threshold-3 policy.
 */
class SignedTransactionWireParityTest {
    @Test
    fun `canonical versioned transactions retain their exact signed bytes`() {
        val signerCounts = mapOf(
            "direct" to 0,
            "one_member" to 1,
            "weighted" to 2,
            "below_threshold" to 1,
        )
        for ((name, count) in signerCounts) {
            val wire = vector(name)
            val transaction = SignedTransactionEncoder.decodeVersioned(wire)
            val payload = NoritoJavaCodecAdapter(753).decodeTransaction(transaction.encodedPayload())
            assertTrue(transaction.authorityWitness().binds(AccountIdCodec.parse(payload.authority, 753)), name)
            assertEquals(count, transaction.multisigSignatures().orElse(null)?.signatures?.size ?: 0, name)
            assertContentEquals(wire, SignedTransactionEncoder.encodeVersioned(transaction), name)
        }
    }

    @Test
    fun `weighted authority and signatures round-trip in both supported explicit layouts`() {
        val versioned = vector("weighted")
        val compact = versioned.copyOfRange(1, versioned.size)
        for ((layout, original) in listOf(WireLayout.COMPACT to compact, WireLayout.DENSE to vector("weighted_dense"))) {
            val transaction = SignedTransactionEncoder.decode(original, layout)
            val payload = NoritoJavaCodecAdapter(753, layout = layout).decodeTransaction(transaction.encodedPayload())
            assertTrue(transaction.authorityWitness().binds(AccountIdCodec.parse(payload.authority, 753)), layout.name)
            assertEquals(2, transaction.multisigSignatures().get().signatures.size)
            assertContentEquals(original, SignedTransactionEncoder.encode(transaction, layout), layout.name)
        }
    }

    @Test
    fun `unframed fields in either multisignature structure are refused`() {
        for (name in listOf("unframed_witness_and_bundle", "unframed_witness", "unframed_bundle")) {
            assertFailsWith<NoritoException>(name) { SignedTransactionEncoder.decodeVersioned(vector(name)) }
        }
    }

    @Test
    fun `a signed transaction without a witness is refused`() {
        assertFailsWith<NoritoException> { SignedTransactionEncoder.decodeVersioned(vector("missing_witness")) }
    }

    @Test
    fun `reordering witness members leaves the payload unchanged and fails authority binding`() {
        val original = SignedTransactionEncoder.decodeVersioned(vector("weighted"))
        val reordered = SignedTransactionEncoder.decodeVersioned(vector("reordered_witness"))
        assertContentEquals(original.encodedPayload(), reordered.encodedPayload())
        val payload = NoritoJavaCodecAdapter(753).decodeTransaction(original.encodedPayload())
        val authority = AccountIdCodec.parse(payload.authority, 753)
        assertTrue(original.authorityWitness().binds(authority))
        assertFalse(reordered.authorityWitness().binds(authority))
    }

    private val vectors: Map<*, *> by lazy {
        val input = checkNotNull(javaClass.getResourceAsStream("signed_transaction_wire_v1.json"))
        input.bufferedReader(Charsets.UTF_8).use { JsonParser.parse(it.readText()) as Map<*, *> }
    }

    private fun vector(name: String): ByteArray = Base64.getDecoder().decode(vectors[name] as String)
}
