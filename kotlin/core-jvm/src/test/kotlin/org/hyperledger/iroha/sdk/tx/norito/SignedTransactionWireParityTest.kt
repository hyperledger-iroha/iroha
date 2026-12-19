package org.hyperledger.iroha.sdk.tx.norito

import java.util.Base64
import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.WireLayout
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.MultisigSignatures
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertIs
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
        assertFailsWith<NoritoException> { SignedTransactionEncoder.encodeVersioned(reordered) }
    }

    @Test
    fun `emission requires the full witness to bind even when a member did not sign`() {
        for (name in listOf("direct", "one_member", "below_threshold")) {
            val wire = vector(name)
            val original = SignedTransactionEncoder.decodeVersioned(wire)
            val payload = NoritoJavaCodecAdapter(753).decodeTransaction(original.encodedPayload())
            val authority = AccountIdCodec.parse(payload.authority, 753)
            val decoder = NoritoDecoder(wire, WireLayout.COMPACT)
            assertEquals(1, decoder.readByte())
            repeat(3) { decoder.readBytes(decoder.readLength(true).toInt()) }
            val missing = wire.copyOf(wire.size - decoder.remaining())
            assertFailsWith<NoritoException> { SignedTransactionEncoder.decodeVersioned(missing) }
            val witness = decoder.readBytes(decoder.readLength(true).toInt())
            assertEquals(0, decoder.remaining())
            if (name == "direct") {
                assertContentEquals(
                    byteArrayOf(0, 0, 0, 0, 4, 0, 0, 0, 0, 40, 32) + ByteArray(7) +
                        assertIs<AuthorityWitness.Single>(original.authorityWitness()).key(),
                    witness,
                )
            }
            for (offset in listOf(0, 5, witness.lastIndex)) {
                val changed = wire.copyOf()
                val index = wire.size - witness.size + offset
                changed[index] = (changed[index].toInt() xor 1).toByte()
                if (offset == 0 || (offset == 5 && name != "direct")) {
                    // Changing the variant or the policy version's framing corrupts the record.
                    assertFailsWith<NoritoException> { SignedTransactionEncoder.decodeVersioned(changed) }
                } else {
                    // A different algorithm, key, or last member weight leaves framing intact.
                    val inspected = SignedTransactionEncoder.decodeVersioned(changed)
                    assertContentEquals(original.encodedPayload(), inspected.encodedPayload())
                    assertFalse(inspected.authorityWitness().binds(authority))
                    assertFailsWith<NoritoException> { SignedTransactionEncoder.encodeVersioned(inspected) }
                }
            }
        }
    }

    @Test
    fun `canonical bundle presence ordering and primary signature are required`() {
        val direct = SignedTransactionEncoder.decodeVersioned(vector("direct"))
        val weighted = SignedTransactionEncoder.decodeVersioned(vector("weighted"))
        val members = weighted.multisigSignatures().get().signatures
        assertFailsWith<IllegalArgumentException> { direct.toBuilder().setMultisigSignatures(members).build() }
        assertFailsWith<IllegalArgumentException> {
            weighted.toBuilder().setMultisigSignatures(null as MultisigSignatures?).build()
        }
        assertFailsWith<IllegalArgumentException> { weighted.toBuilder().setMultisigSignatures(emptyList()) }
        assertFailsWith<IllegalArgumentException> {
            weighted.toBuilder().setMultisigSignatures(listOf(members[0], members[0]))
        }
        assertFailsWith<IllegalArgumentException> {
            weighted.toBuilder().setSignature(members[1].signature()).setMultisigSignatures(members.reversed())
        }
        assertFailsWith<IllegalArgumentException> { weighted.toBuilder().setSignature(direct.signature()).build() }
    }

    @Test
    fun `wire refuses repeated or out of range bundle indexes in both layouts`() {
        val compact = vector("weighted").let { it.copyOfRange(1, it.size) }
        for ((layout, wire) in listOf(WireLayout.COMPACT to compact, WireLayout.DENSE to vector("weighted_dense"))) {
            // Walk the signed record, Option, signatures record and vector to reach
            // the member field without relying on particular signature sizes.
            val decoder = NoritoDecoder(wire, layout)
            fun size() = decoder.readLength(true).toInt()
            repeat(2) { decoder.readBytes(size()) }
            size()
            assertEquals(1, decoder.readByte())
            size()
            size()
            assertEquals(2L, decoder.readCount())
            val firstSize = size()
            val first = wire.size - decoder.remaining()
            decoder.readBytes(firstSize)
            size()
            val second = wire.size - decoder.remaining()
            assertEquals(2, size())
            for (bad in listOf(wire[first + 1], 0xFF.toByte())) {
                val changed = wire.copyOf()
                changed[second + 1] = bad
                assertFailsWith<NoritoException> { SignedTransactionEncoder.decode(changed, layout) }
            }
        }
    }

    private val vectors: Map<*, *> by lazy {
        val input = checkNotNull(javaClass.getResourceAsStream("signed_transaction_wire_v1.json"))
        input.bufferedReader(Charsets.UTF_8).use { JsonParser.parse(it.readText()) as Map<*, *> }
    }

    private fun vector(name: String): ByteArray = Base64.getDecoder().decode(vectors[name] as String)
}
