// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline.wallet

import android.security.keystore.KeyProperties
import java.security.ProviderException
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertSame
import kotlin.test.assertTrue
import org.junit.jupiter.api.Test

/** Pure admission and failure cases. No simulated signer or private key participates. */
class KagemushaAndroidPqKeyV1Test {
    @Test fun `only the exact 48-byte digest can reach signing`() {
        val digest = ByteArray(48) { it.toByte() }
        val snapshot = PqKeyPolicyV1.digest(digest)
        digest.fill(0)
        assertContentEquals(ByteArray(48) { it.toByte() }, snapshot)
        for (n in listOf(0, 32, 47, 49, 64)) {
            assertFailsWith<IllegalArgumentException> { PqKeyPolicyV1.digest(ByteArray(n)) }
        }
    }

    @Test fun `gating requires API 37 and KeyMint 5 and never looks up missing APIs`() {
        assertFalse(PqKeyPolicyV1.supported(36) { error("unsupported API") })
        assertFalse(PqKeyPolicyV1.supported(37) { 400 >= it })
        assertTrue(PqKeyPolicyV1.supported(37) { threshold ->
            assertEquals(500, threshold)
            true
        })
        assertTrue(PqKeyPolicyV1.supported(38) { 600 >= it })
    }

    @Test fun `handles are copied and cannot address a payment key`() {
        val token = ByteArray(32) { 0xbc.toByte() }
        val copy = PqKeyPolicyV1.identifier(token)
        token.fill(0)
        assertEquals("kgm-pq65-v1-" + "bc".repeat(32), PqKeyPolicyV1.alias(copy))
        assertNotEquals(kagemushaWalletAndroidAliasV1(copy), PqKeyPolicyV1.alias(copy))
        for (bad in listOf(token, ByteArray(31) { 1 }, ByteArray(33) { 1 })) {
            assertFailsWith<IllegalArgumentException> { PqKeyPolicyV1.identifier(bad) }
            assertFailsWith<IllegalArgumentException> { PqKeyPolicyV1.alias(bad) }
        }
    }

    @Test fun `raw ML-DSA-65 extraction accepts just the canonical parameter set and encoding`() {
        val prefix = "308207b2300b0609608648016503040312038207a100".chunked(2)
            .map { it.toInt(16).toByte() }.toByteArray()
        val expected = ByteArray(1952) { it.toByte() }
        val original = prefix + expected
        val raw = PqKeyPolicyV1.raw(original)
        assertContentEquals(expected, raw)
        raw.fill(0)
        assertContentEquals(expected, PqKeyPolicyV1.raw(original))
        for (i in prefix.indices) {
            val altered = original.copyOf()
            altered[i] = (altered[i].toInt() xor 1).toByte()
            assertFailsWith<IllegalArgumentException> { PqKeyPolicyV1.raw(altered) }
        }
        for (bad in listOf(expected, original + 0.toByte(), original.copyOf(original.size - 1),
            prefix + ByteArray(1952))) {
            assertFailsWith<IllegalArgumentException> { PqKeyPolicyV1.raw(bad) }
        }
    }

    @Test fun `raw hardware readback refuses software imported or repurposed keys`() {
        fun checkKey(
            level: Int = KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT,
            origin: Int = KeyProperties.ORIGIN_GENERATED,
            purposes: Int = KeyProperties.PURPOSE_SIGN,
            uses: Int = KeyProperties.UNRESTRICTED_USAGE_COUNT,
            digests: Array<String> = arrayOf(KeyProperties.DIGEST_NONE),
        ) = PqKeyPolicyV1.checkHardware(level, origin, purposes, uses, digests)

        checkKey()
        checkKey(level = KeyProperties.SECURITY_LEVEL_STRONGBOX)
        assertFailsWith<IllegalStateException> { checkKey(level = KeyProperties.SECURITY_LEVEL_SOFTWARE) }
        assertFailsWith<IllegalStateException> { checkKey(level = -17) }
        assertFailsWith<IllegalStateException> { checkKey(origin = KeyProperties.ORIGIN_IMPORTED) }
        assertFailsWith<IllegalStateException> { checkKey(purposes = KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY) }
        assertFailsWith<IllegalStateException> { checkKey(uses = 1) }
        assertFailsWith<IllegalStateException> { checkKey(digests = arrayOf(KeyProperties.DIGEST_SHA256)) }
        assertFailsWith<IllegalStateException> { checkKey(digests = emptyArray()) }
    }

    @Test fun `failed issuance removes only the new entry and propagates cleanup failures`() {
        var occupied = true
        var removals = 0
        fun remove() { occupied = false; removals++ }
        assertFailsWith<IllegalStateException> {
            PqKeyPolicyV1.createNew({ occupied }, ::remove) { error("collision must not create") }
        }
        assertTrue(occupied)
        assertEquals(0, removals)
        occupied = false
        val failure = ProviderException("attestation refused")
        val thrown = assertFailsWith<ProviderException> {
            PqKeyPolicyV1.createNew({ occupied }, ::remove) {
                occupied = true
                throw failure
            }
        }
        assertSame(failure, thrown)
        assertFalse(occupied)
        assertEquals(1, removals)
        val cleanup = ProviderException("cleanup refused")
        val error = assertFailsWith<ProviderException> {
            PqKeyPolicyV1.createNew({ occupied }, { throw cleanup }) { throw ProviderException("readback") }
        }
        assertSame(cleanup, error.suppressed.single())
        assertEquals(42, PqKeyPolicyV1.createNew({ occupied }, ::remove) { occupied = true; 42 })
        assertEquals(1, removals)
        assertTrue(occupied)
    }
}
