package org.hyperledger.iroha.sdk.crypto

import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.X509EncodedKeySpec
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import org.bouncycastle.crypto.params.Ed25519PublicKeyParameters
import org.bouncycastle.crypto.signers.Ed25519Signer as BcEd25519Signer
import org.hyperledger.iroha.sdk.address.AccountIdBytes

class Ed25519SignerTest {
    @Test
    fun `provider key decoding requires the exact Ed25519 algorithm and length`() {
        val spki = ED25519_SPKI_PREFIX + RFC8032_TEST1_PUBLIC
        assertContentEquals(RFC8032_TEST1_PUBLIC, decodeEd25519Spki(spki))
        assertFailsWith<IllegalArgumentException> { decodeEd25519Spki(null) }
        assertFailsWith<IllegalArgumentException> { decodeEd25519Spki(spki.copyOf(spki.size - 1)) }
        assertFailsWith<IllegalArgumentException> { decodeEd25519Spki(spki.copyOf().also { it[8] = 0 }) }
    }

    @Test
    fun `public key is the raw 32-byte key, not the provider's SPKI encoding`() {
        val signer = rfc8032Test1Signer()

        assertContentEquals(RFC8032_TEST1_PUBLIC, signer.publicKey())
        // The JCA key keeps the provider's X.509 SubjectPublicKeyInfo encoding.
        assertContentEquals(ED25519_SPKI_PREFIX + RFC8032_TEST1_PUBLIC, signer.jcaPublicKey.encoded)
        // Callers receive a copy.
        signer.publicKey().fill(0)
        assertContentEquals(RFC8032_TEST1_PUBLIC, signer.publicKey())
    }

    @Test
    fun `the signer key commits to the account of its raw key and verifies its signatures`() {
        val signer = rfc8032Test1Signer()
        // specs/account_id_commitment.md section 10, vector V1: RFC 8032 TEST 1 as a single key.
        assertEquals(
            "0x0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10",
            AccountIdBytes.singleKey("ed25519", signer.publicKey()).canonicalHex(),
        )

        val message = "iroha".toByteArray()
        val signature = signer.sign(message)
        val prehashed = IrohaHash.prehash(message)
        val verifier = BcEd25519Signer()
        verifier.init(false, Ed25519PublicKeyParameters(signer.publicKey(), 0))
        verifier.update(prehashed, 0, prehashed.size)
        assertTrue(verifier.verifySignature(signature))
        assertEquals("Ed25519", signer.algorithm())
    }

    @Test
    fun `a public key that is not an Ed25519 SPKI is refused`() {
        val signer = rfc8032Test1Signer()
        val ecKey = KeyPairGenerator.getInstance("EC").apply { initialize(256) }.generateKeyPair().public
        assertFailsWith<IllegalArgumentException> { Ed25519Signer(privateKey(), ecKey) }
        assertContentEquals(RFC8032_TEST1_PUBLIC, signer.publicKey())
    }

    private fun rfc8032Test1Signer(): Ed25519Signer {
        val publicKey = KeyFactory.getInstance("Ed25519")
            .generatePublic(X509EncodedKeySpec(ED25519_SPKI_PREFIX + RFC8032_TEST1_PUBLIC))
        return Ed25519Signer(privateKey(), publicKey)
    }

    private fun privateKey() = KeyFactory.getInstance("Ed25519")
        .generatePrivate(PKCS8EncodedKeySpec(ED25519_PKCS8_PREFIX + RFC8032_TEST1_SEED))

    private companion object {
        val RFC8032_TEST1_SEED = hex("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60")
        val RFC8032_TEST1_PUBLIC = hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
        val ED25519_SPKI_PREFIX = hex("302a300506032b6570032100")
        val ED25519_PKCS8_PREFIX = hex("302e020100300506032b657004220420")

        fun hex(value: String): ByteArray =
            ByteArray(value.length / 2) { value.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
    }
}
