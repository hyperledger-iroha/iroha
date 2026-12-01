package org.hyperledger.iroha.sdk.crypto

import java.security.MessageDigest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class MlDsa87KeyPairTest {
    @Test
    fun nistFipsSeedAndContextAreBound() {
        // ACVP ML-DSA-keyGen-FIPS204, test case 51.
        val seed = "a16f5b0796703e2d1a0140a35cbf36efabe70e752ba59b6a9a0e9c4b05302f73".hexToByteArray()
        val expected = "33f49649f05ec2fc3b050007b18ade043bbc8d1c0ded03a269d540486daaa5f4".hexToByteArray()
        val key = MlDsa87KeyPair.fromFipsSeed(seed)
        seed.fill(0)
        key.publicKey.fill(0)
        assertContentEquals(expected, MessageDigest.getInstance("SHA-256").digest(key.publicKey))
        val context = "iroha:transaction:ml-dsa-87:authorization:v1".toByteArray()
        val message = "message".toByteArray()
        val signature = key.sign(context, message)
        assertEquals(4627, signature.size)
        assertTrue(MlDsa87KeyPair.verify(key.publicKey, context, message, signature))
        assertFalse(MlDsa87KeyPair.verify(key.publicKey, byteArrayOf(), message, signature))
        assertFalse(MlDsa87KeyPair.verify(key.publicKey, context, byteArrayOf(), signature))
        assertFalse(MlDsa87KeyPair.verify(key.publicKey, context, message, signature.copyOf(4626)))
        val other = MlDsa87KeyPair.generate()
        assertEquals(2592, other.publicKey.size)
        assertFalse(MlDsa87KeyPair.verify(other.publicKey, context, message, signature))
        val limit = ByteArray(255) { 0x31 }
        val withLimit = key.sign(limit, byteArrayOf())
        assertTrue(MlDsa87KeyPair.verify(key.publicKey, limit, byteArrayOf(), withLimit))
        assertFailsWith<IllegalArgumentException> { key.sign(ByteArray(256), message) }
        assertFailsWith<IllegalArgumentException> { MlDsa87KeyPair.fromFipsSeed(ByteArray(32)) }
        assertFailsWith<IllegalArgumentException> { SigningAlgorithm.fromBridgeCode(11) }
    }
}
