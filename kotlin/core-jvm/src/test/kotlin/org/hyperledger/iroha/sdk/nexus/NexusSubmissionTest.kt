package org.hyperledger.iroha.sdk.nexus

import java.io.IOException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeoutException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.ClientResponse
import org.hyperledger.iroha.sdk.client.PipelineStatusOptions
import org.hyperledger.iroha.sdk.client.TransactionFinality

class NexusSubmissionTest {
    private val hash = "ab".repeat(32)
    private val accepted = ClientResponse(202, byteArrayOf(), "accepted", hash)
    private val applied = mapOf(
        "hash" to hash,
        "status" to mapOf("kind" to "Applied", "block_height" to 7),
        "scope" to "global",
        "resolved_from" to "state",
    )

    @Test
    fun `applied evidence cannot combine an unconfirmed hint with a later state read`() {
        val hint = applied + ("status" to mapOf("kind" to "Applied"))
        val changing = object : Map<String, Any> by hint {
            var reads = 0
            override fun get(key: String): Any? =
                if (key == "resolved_from" && reads++ == 0) "cache" else hint[key]
        }
        assertFailsWith<IllegalStateException> { TransactionFinality.requireApplied(changing, hash) }
        assertEquals(1, changing.reads)
    }

    @Test
    fun `receipt retains the exact snapshot admitted by finality`() {
        val observed = applied.toMutableMap()
        val (_, final) = submitNexusTransaction(
            hash, NexusFinalizeOptions(pipelineStatusOptions = PipelineStatusOptions(timeoutMillis = null)),
            submit = { CompletableFuture.completedFuture(accepted) },
            waitForStatus = { CompletableFuture.completedFuture(observed) },
        )
        observed.clear()
        assertEquals(applied, final)
    }

    @Test
    fun `only an explicit no-wait request can omit finality`() {
        var submissions = 0
        var waits = 0
        fun run(wait: Boolean) = submitNexusTransaction(
            hash, NexusFinalizeOptions(wait),
            submit = {
                submissions++
                CompletableFuture.completedFuture(accepted)
            },
            waitForStatus = {
                waits++
                CompletableFuture.completedFuture(null)
            },
        )
        val error = assertFailsWith<NexusAppError> { run(true) }
        assertEquals("status_wait_non_applied", error.code)
        assertEquals(hash, error.transactionHashHex)
        assertNull(run(false).second)
        assertEquals(2, submissions)
        assertEquals(1, waits)
    }

    @Test
    fun `a rejected submission cannot produce a receipt or start a status wait`() {
        for (response in listOf(
            ClientResponse(422, byteArrayOf(), "rejected", hash),
            ClientResponse(202, byteArrayOf(), "contradictory", hash, "rejected"),
        )) {
            var submissions = 0
            val error = assertFailsWith<NexusAppError> {
                submitNexusTransaction(
                    hash, NexusFinalizeOptions(),
                    submit = {
                        submissions++
                        CompletableFuture.completedFuture(response)
                    },
                    waitForStatus = { error("unaccepted submission must not start polling") },
                )
            }
            assertEquals("submit_failed", error.code)
            assertEquals(hash, error.transactionHashHex)
            assertEquals(1, submissions)
        }
    }

    @Test
    fun `lost responses and mismatched hashes retain the local reconciliation identity`() {
        for (phase in listOf("submit", "status", "mismatch")) {
            val failure = IOException("response unavailable")
            var submissions = 0
            var waits = 0
            val error = assertFailsWith<NexusAppError> {
                submitNexusTransaction(
                    hash, NexusFinalizeOptions(),
                    submit = {
                        submissions++
                        when (phase) {
                            "submit" -> throw failure
                            "mismatch" -> CompletableFuture.completedFuture(
                                ClientResponse(202, byteArrayOf(), "accepted", "cd".repeat(32)),
                            )
                            else -> CompletableFuture.completedFuture(accepted)
                        }
                    },
                    waitForStatus = {
                        waits++
                        CompletableFuture<Map<String, Any>>().also { it.completeExceptionally(failure) }
                    },
                )
            }
            val code = when (phase) {
                "submit" -> "submit_failed"
                "mismatch" -> "transaction_hash_mismatch"
                else -> "status_wait_failed"
            }
            assertEquals(code, error.code)
            assertEquals(hash, error.transactionHashHex)
            if (phase != "mismatch") assertSame(failure, error.cause)
            assertEquals(1, submissions)
            assertEquals(if (phase == "status") 1 else 0, waits)
        }
    }

    @Test
    fun `a stalled status read is cancelled and zero budget performs no read`() {
        for (timeout in listOf(0L, 50L)) {
            val pending = CompletableFuture<Map<String, Any>>()
            var reads = 0
            val error = assertFailsWith<NexusAppError> {
                submitNexusTransaction(
                    hash, NexusFinalizeOptions(pipelineStatusOptions = PipelineStatusOptions(timeoutMillis = timeout)),
                    submit = { CompletableFuture.completedFuture(accepted) },
                    waitForStatus = {
                        reads++
                        pending
                    },
                )
            }
            assertEquals("status_wait_failed", error.code)
            assertEquals(hash, error.transactionHashHex)
            assertIs<TimeoutException>(error.cause)
            if (timeout == 0L) assertEquals(0, reads) else assertTrue(pending.isCancelled)
        }
    }

    @Test
    fun `late delegated finality cannot authorize a receipt`() {
        val error = assertFailsWith<NexusAppError> {
            submitNexusTransaction(
                hash, NexusFinalizeOptions(pipelineStatusOptions = PipelineStatusOptions(timeoutMillis = 1)),
                submit = { CompletableFuture.completedFuture(accepted) },
                waitForStatus = {
                    Thread.sleep(15)
                    CompletableFuture.completedFuture(applied)
                },
            )
        }
        assertEquals("status_wait_failed", error.code)
        assertEquals(hash, error.transactionHashHex)
        assertIs<TimeoutException>(error.cause)
    }
}
