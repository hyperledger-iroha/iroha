package org.hyperledger.iroha.sdk.connect

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/** Connect full-jitter vectors shared with the Rust, Swift and JavaScript policies. */
class ConnectRetryPolicyTest {
    @Test
    fun defaultDelaysMatchUnsignedSamplesAcrossSdks() {
        val policy = ConnectRetryPolicy()
        val zeros = ByteArray(32)
        val sequential = ByteArray(32) { it.toByte() }
        val caps = listOf(5_000L, 10_000L, 20_000L, 40_000L, 60_000L, 60_000L)
        val zeroDelays = listOf(2_236L, 4_203L, 9_051L, 15_827L, 44_159L, 3_907L)
        val sequentialDelays = listOf(4_133L, 1_579L, 16_071L, 30_438L, 7_169L, 20_790L)
        for (attempt in caps.indices) {
            assertEquals(caps[attempt], policy.capMillis(attempt))
            assertEquals(zeroDelays[attempt], policy.delayMillis(attempt, zeros))
            assertEquals(sequentialDelays[attempt], policy.delayMillis(attempt, sequential))
        }
    }

    @Test
    fun maximumDelayRemainsNonNegativeAtAndBeyondSaturation() {
        val policy = ConnectRetryPolicy(1, Long.MAX_VALUE)
        val seed = ByteArray(32)
        assertEquals(1L shl 62, policy.capMillis(62))
        assertEquals(Long.MAX_VALUE, policy.capMillis(63))
        assertEquals(3_397_544_816_306_154_261L, policy.delayMillis(63, seed))
        assertEquals(4_011_406_532_472_115_807L, policy.delayMillis(Int.MAX_VALUE, seed))
        assertEquals(0L, ConnectRetryPolicy(0, Long.MAX_VALUE).delayMillis(Int.MAX_VALUE, seed))
    }

    @Test
    fun seedSlicesUseOnlyRequestedBytesIncludingAPartialFinalChunk() {
        val seed = ByteArray(34) { (it - 1).toByte() }
        val policy = ConnectRetryPolicy()
        assertEquals(4_133L, policy.delayMillis(0, seed, 1, 32))
        assertEquals(6_683L, policy.delayMillis(1, seed, 2, 11))
        assertEquals(policy.delayMillis(2, byteArrayOf()), policy.delayMillis(2, seed, seed.size, 0))
    }

    @Test
    fun seedSlicesRejectOverflowAndNegativeBounds() {
        val seed = ByteArray(32)
        val policy = ConnectRetryPolicy()
        assertFailsWith<IllegalArgumentException> { policy.delayMillis(1, seed, Int.MAX_VALUE, 2) }
        assertFailsWith<IllegalArgumentException> { policy.delayMillis(1, seed, 1, Int.MAX_VALUE) }
        assertFailsWith<IllegalArgumentException> { policy.delayMillis(1, seed, -1, 0) }
        assertFailsWith<IllegalArgumentException> { policy.delayMillis(1, seed, 1, -1) }
    }
}
