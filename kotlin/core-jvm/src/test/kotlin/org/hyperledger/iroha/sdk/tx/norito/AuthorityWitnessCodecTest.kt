package org.hyperledger.iroha.sdk.tx.norito

import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.AuthorityWitnessMember
import org.hyperledger.iroha.sdk.tx.MultisigSignature
import org.hyperledger.iroha.sdk.tx.MultisigSignatures
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith

/**
 * The Norito form of the authority witness against the vectors of
 * `specs/account_id_commitment.md` section 5.2, which Rust pins in
 * `iroha_data_model::account::witness::codec_tests`.
 */
class AuthorityWitnessCodecTest {
    @Test
    fun singleKeyPayloadsArePinned() {
        // V1: tag 0, field(u32 Ed25519 = 0), field(u64 count 32 then the key): 50 bytes.
        val v1 = AuthorityWitness.single(SigningAlgorithm.ED25519, hex(RFC8032_TEST1))
        val v1Bytes = AuthorityWitnessCodec.encode(v1)
        assertEquals("00000000040000000028" + "2000000000000000" + RFC8032_TEST1, hex(v1Bytes))
        assertEquals(50, v1Bytes.size)
        assertEquals(v1, AuthorityWitnessCodec.decode(v1Bytes))
        // V2: secp256k1 has wire tag 1 and a 33-byte key.
        val v2 = AuthorityWitness.single(SigningAlgorithm.SECP256K1, hex(V2_SECP256K1))
        assertEquals("00000000040100000029" + "2100000000000000" + V2_SECP256K1, hex(AuthorityWitnessCodec.encode(v2)))
    }

    @Test
    fun multisigPayloadIsPinned() {
        // V5: tag 1, then the policy record. A member is field(u32 algorithm) 5 bytes,
        // field(key) 41 and field(u16 weight) 3.
        fun member(key: String) = "31" + "040000000028" + "2000000000000000" + key + "020100"
        val members = listOf(RFC8032_TEST2, RFC8032_TEST1, RFC8032_TEST3).joinToString("") { member(it) }
        val sequence = "0300000000000000$members"
        assertEquals(158, sequence.length / 2)
        val record = "0101020200" + "9e01" + sequence
        assertEquals(165, record.length / 2)
        val expected = "01000000" + "a501" + record
        assertEquals(expected, hex(AuthorityWitnessCodec.encode(v5Witness())))
        assertEquals(v5Witness(), AuthorityWitnessCodec.decode(hex(expected)))
    }

    @Test
    fun everyVariantAndAlgorithmRoundTripsWithoutKeyValidation() {
        // The decoder validates no key and no policy shape: bytes that are no key, an empty
        // policy and an unknown policy version all round-trip.
        val witnesses = SigningAlgorithm.values().sortedBy { it.bridgeCode }.mapIndexed { index, algorithm ->
            AuthorityWitness.single(algorithm, ByteArray(index * 7) { index.toByte() })
        } + listOf(
            v5Witness(),
            AuthorityWitness.multisig(
                1,
                3,
                SigningAlgorithm.values().map { AuthorityWitnessMember(it, ByteArray(3) { 0xA5.toByte() }, 1) },
            ),
            AuthorityWitness.multisig(0, 0, emptyList()),
        )
        assertEquals(13, SigningAlgorithm.values().size)
        for (witness in witnesses) {
            val encoded = AuthorityWitnessCodec.encode(witness)
            val decoded = AuthorityWitnessCodec.decode(encoded)
            assertEquals(witness, decoded)
            assertContentEquals(encoded, AuthorityWitnessCodec.encode(decoded))
        }
    }

    @Test
    fun decodingChecksTheFramingAndTheAlgorithmTag() {
        // Thirty-one bytes are no Ed25519 key, and decoding does not care.
        val valid = AuthorityWitnessCodec.encode(AuthorityWitness.single(SigningAlgorithm.ED25519, ByteArray(31) { 0x11 }))
        AuthorityWitnessCodec.decode(valid)

        // Every algorithm wire tag past the last one is refused (bytes 5..9 are the tag).
        for (tag in listOf(13L, 0x7FL, 0xFFL, 0x100L, 0xFFFF_FFFFL)) {
            val bytes = valid.copyOf()
            for (index in 0 until 4) bytes[5 + index] = (tag ushr (8 * index)).toByte()
            assertFailsWith<IllegalArgumentException>("algorithm tag $tag") { AuthorityWitnessCodec.decode(bytes) }
        }
        // A variant tag other than 0 and 1.
        val badVariant = valid.copyOf().also { it[0] = 2 }
        assertFailsWith<IllegalArgumentException> { AuthorityWitnessCodec.decode(badVariant) }
        // A key count (bytes 10..18) that disagrees with its field length.
        val badCount = valid.copyOf().also { it[10] = 32 }
        assertFails { AuthorityWitnessCodec.decode(badCount) }
        // Truncated, and a trailing byte.
        assertFails { AuthorityWitnessCodec.decode(valid.copyOf(valid.size - 1)) }
        assertFailsWith<IllegalArgumentException> { AuthorityWitnessCodec.decode(valid + byteArrayOf(0)) }
    }

    @Test
    fun aValidatedBundleKeepsItsMemberOrder() {
        val members = mutableListOf(MultisigSignature(0, byteArrayOf(1)), MultisigSignature(1, byteArrayOf(2)))
        val bundle = MultisigSignatures.of(members)
        members.reverse()
        assertFailsWith<UnsupportedOperationException> {
            (bundle.signatures as MutableList).reverse()
        }
        assertEquals(listOf(0, 1), bundle.signatures.map { it.member })
    }

    @Test
    fun aTransactionRefusesABundleThatDoesNotFitItsWitness() {
        val primary = ByteArray(64) { 0x24 }
        fun build(witness: AuthorityWitness, bundle: MultisigSignatures?) = SignedTransaction.builder()
            .setEncodedPayload(byteArrayOf(0))
            .setSignature(primary)
            .setAuthorityWitness(witness)
            .setSchemaName("iroha.test.SignedTransaction")
            .setMultisigSignatures(bundle)
            .build()
        val single = AuthorityWitness.single(SigningAlgorithm.ED25519, hex(RFC8032_TEST1))
        build(single, null)
        // Step W2b: a single-key authority carries no bundle and a multisig one carries one.
        assertFailsWith<IllegalArgumentException> { build(single, MultisigSignatures.of(MultisigSignature(0, primary))) }
        assertFailsWith<IllegalArgumentException> { build(v5Witness(), null) }
        // The primary signature is the first entry's.
        assertFailsWith<IllegalArgumentException> {
            build(v5Witness(), MultisigSignatures.of(MultisigSignature(0, ByteArray(64) { 0x42 })))
        }
        // Every entry names a member of the policy (three members: indices 0 to 2).
        assertFailsWith<IllegalArgumentException> {
            build(v5Witness(), MultisigSignatures.of(MultisigSignature(0, primary), MultisigSignature(3, primary)))
        }
        // Members are strictly increasing.
        assertFailsWith<IllegalArgumentException> {
            MultisigSignatures.of(MultisigSignature(1, primary), MultisigSignature(1, primary))
        }
        assertFailsWith<IllegalArgumentException> { MultisigSignature(0x1_0000, primary) }
    }

    private companion object {
        /** RFC 8032 section 7.1 TEST 1, TEST 2 and TEST 3 public keys. */
        const val RFC8032_TEST1 = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a"
        const val RFC8032_TEST2 = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"
        const val RFC8032_TEST3 = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"

        /** Vector V2's secp256k1 key (`fixtures/account/secp256k1_public_key.hex`). */
        const val V2_SECP256K1 = "0312273e8810581e58948d3fb8f9e8ad53aaa21492ebb8703915bbb565a21b7fcc"

        /** Vector V5: 2-of-3 Ed25519, members in canonical order. */
        fun v5Witness(): AuthorityWitness = AuthorityWitness.multisig(
            1,
            2,
            listOf(RFC8032_TEST2, RFC8032_TEST1, RFC8032_TEST3).map {
                AuthorityWitnessMember(SigningAlgorithm.ED25519, hex(it), 1)
            },
        )

        fun hex(text: String): ByteArray = ByteArray(text.length / 2) { text.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

        fun hex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it.toInt() and 0xFF) }
    }
}
