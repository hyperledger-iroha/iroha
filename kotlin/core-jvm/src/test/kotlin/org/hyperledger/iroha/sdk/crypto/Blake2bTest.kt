package org.hyperledger.iroha.sdk.crypto

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse

class Blake2bTest {
    @Test
    fun `fixed and variable digests match reference vectors`() {
        val message = "abc".toByteArray()
        val digest256 = hex("bddd813c634239723171ef3fee98579b94964e3bb1cb3e427262c8c068d52319")
        val digest512 = hex(
            "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d" +
                "17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923",
        )

        assertContentEquals(digest256, Blake2b.digest256(message))
        assertContentEquals(digest256, Blake2b.digest(message))
        assertContentEquals(digest512, Blake2b.digest512(message))
        assertContentEquals(hex("d8bb14d833d59559"), Blake2b.digest(message, 8))
    }

    @Test
    fun `variable digest rejects invalid output lengths`() {
        assertFailsWith<IllegalArgumentException> { Blake2b.digest(byteArrayOf(), 0) }
        assertFailsWith<IllegalArgumentException> { Blake2b.digest(byteArrayOf(), 65) }
    }

    @Test
    fun `personalized digest matches the account commitment check values`() {
        // specs/account_id_commitment.md section 10: BLAKE2b("abc", person = "iroha:acct:id:v1").
        val message = "abc".toByteArray()
        val person = "iroha:acct:id:v1".toByteArray(Charsets.US_ASCII)
        val digest384 = Blake2b.digest(message, 48, person)
        val digest256 = Blake2b.digest(message, 32, person)

        assertContentEquals(
            hex(
                "94288dad9e877de98eb3311679e8c0bdb01ad58327c85972194263470731b4f9" +
                    "97b5b20818ab26a410564a1fbfc189c4",
            ),
            digest384,
        )
        assertContentEquals(hex("f2798486c175159fbe724098203a8de4b3302f18bc93dbbd9bf648d14cc996ed"), digest256)
        assertFalse(digest384.copyOf(32).contentEquals(digest256))
        assertFalse(Blake2b.digest(message, 48).contentEquals(digest384))
    }

    @Test
    fun `personalized digest rejects invalid parameters`() {
        val person = ByteArray(Blake2b.PERSONALIZATION_LENGTH)
        assertFailsWith<IllegalArgumentException> { Blake2b.digest(byteArrayOf(), 0, person) }
        assertFailsWith<IllegalArgumentException> { Blake2b.digest(byteArrayOf(), 65, person) }
        assertFailsWith<IllegalArgumentException> { Blake2b.digest(byteArrayOf(), 48, ByteArray(15)) }
        assertFailsWith<IllegalArgumentException> { Blake2b.digest(byteArrayOf(), 48, ByteArray(17)) }
    }
}

private fun hex(value: String): ByteArray =
    ByteArray(value.length / 2) { index ->
        value.substring(index * 2, index * 2 + 2).toInt(16).toByte()
    }
