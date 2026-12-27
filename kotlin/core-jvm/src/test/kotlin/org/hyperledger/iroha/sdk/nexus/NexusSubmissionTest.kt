package org.hyperledger.iroha.sdk.nexus

import java.io.IOException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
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
    fun `observer edits cannot turn a delegated rejection into an applied receipt`() {
        val status = mutableMapOf<String, Any>("kind" to "Rejected", "block_height" to 7)
        val rejected = applied + ("status" to status)
        var callbacks = 0
        val options = PipelineStatusOptions(25, null, 3) { kind, payload, attempt ->
            callbacks++
            assertEquals("Rejected", kind)
            assertEquals(1, attempt)
            assertEquals(rejected, payload)
            @Suppress("UNCHECKED_CAST")
            val editable = payload["status"] as MutableMap<String, Any>
            try {
                editable["kind"] = "Applied"
            } catch (_: UnsupportedOperationException) {
                // Standard transports already supply immutable snapshots.
            }
        }
        val failure = assertFailsWith<NexusAppError> {
            submitNexusTransaction(
                hash, NexusFinalizeOptions(pipelineStatusOptions = options),
                submit = { CompletableFuture.completedFuture(accepted) },
                waitForStatus = { delegated ->
                    checkNotNull(delegated)
                    assertEquals(25L, delegated.intervalMillis)
                    assertNull(delegated.timeoutMillis)
                    assertEquals(3, delegated.maxAttempts)
                    checkNotNull(delegated.observer).onStatus("Rejected", rejected, 1)
                    CompletableFuture.completedFuture(rejected)
                },
            )
        }
        assertEquals("status_wait_non_applied", failure.code)
        assertEquals(hash, failure.transactionHashHex)
        assertEquals(1, callbacks)
        assertEquals("Rejected", status["kind"])
    }

    @Test
    fun `a delegated observer stops after completion or a failed wait`() {
        for (fail in listOf(false, true)) {
            lateinit var callback: PipelineStatusOptions.StatusObserver
            val observed = mutableListOf<String>()
            val options = PipelineStatusOptions { kind, _, _ -> observed.add(kind) }
            val result = runCatching {
                submitNexusTransaction(
                    hash, NexusFinalizeOptions(pipelineStatusOptions = options),
                    submit = { CompletableFuture.completedFuture(accepted) },
                    waitForStatus = { delegated ->
                        callback = checkNotNull(delegated?.observer)
                        callback.onStatus("", emptyMap(), 1)
                        if (fail) throw IOException("unavailable")
                        CompletableFuture.completedFuture(applied)
                    },
                )
            }
            assertEquals(fail, result.isFailure)
            callback.onStatus("Applied", applied, 2)
            assertEquals(listOf(""), observed)
        }
    }

    @Test
    fun `interruption while copying a delegated observation suppresses the callback`() {
        var callbacks = 0
        val options = PipelineStatusOptions { _, _, _ -> callbacks++ }
        val interrupting = object : Map<String, Any> by applied {
            override fun get(key: String): Any? {
                if (key == "status") Thread.currentThread().interrupt()
                return applied[key]
            }
        }
        val error = try {
            assertFailsWith<NexusAppError> {
                submitNexusTransaction(
                    hash, NexusFinalizeOptions(pipelineStatusOptions = options),
                    submit = { CompletableFuture.completedFuture(accepted) },
                    waitForStatus = { delegated ->
                        checkNotNull(delegated?.observer).onStatus("Applied", interrupting, 1)
                        CompletableFuture.completedFuture(applied)
                    },
                )
            }
        } finally {
            Thread.interrupted()
        }
        assertIs<InterruptedException>(error.cause)
        assertEquals(0, callbacks)
    }

    @Test
    fun `a callback from cancelling an interrupted delegated read is ignored`() {
        var callbacks = 0
        val options = PipelineStatusOptions(timeoutMillis = null) { _, _, _ -> callbacks++ }
        val error = try {
            assertFailsWith<NexusAppError> {
                submitNexusTransaction(
                    hash, NexusFinalizeOptions(pipelineStatusOptions = options),
                    submit = { CompletableFuture.completedFuture(accepted) },
                    waitForStatus = { delegated ->
                        val observer = checkNotNull(delegated?.observer)
                        object : CompletableFuture<Map<String, Any>>() {
                            override fun get(): Map<String, Any> {
                                Thread.currentThread().interrupt()
                                return super.get()
                            }

                            override fun cancel(mayInterruptIfRunning: Boolean): Boolean {
                                observer.onStatus("Applied", applied, 1)
                                return super.cancel(mayInterruptIfRunning)
                            }
                        }
                    },
                )
            }
        } finally {
            Thread.interrupted()
        }
        assertIs<InterruptedException>(error.cause)
        assertEquals(0, callbacks)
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
    fun `interruption before dispatch or between stages prevents further work`() {
        for (phase in listOf("before", "submitted", "observed")) {
            var dispatches = 0
            var waits = 0
            val failure = try {
                if (phase == "before") Thread.currentThread().interrupt()
                assertFailsWith<NexusAppError> {
                    submitNexusTransaction(
                        hash, NexusFinalizeOptions(),
                        submit = {
                            dispatches++
                            if (phase == "submitted") Thread.currentThread().interrupt()
                            CompletableFuture.completedFuture(accepted)
                        },
                        waitForStatus = {
                            waits++
                            Thread.currentThread().interrupt()
                            CompletableFuture.completedFuture(applied)
                        },
                    )
                }.also { assertTrue(Thread.currentThread().isInterrupted) }
            } finally {
                Thread.interrupted()
            }
            assertIs<InterruptedException>(failure.cause)
            assertEquals(hash, failure.transactionHashHex)
            assertEquals(if (phase == "before") 0 else 1, dispatches)
            assertEquals(if (phase == "observed") 1 else 0, waits)
        }
    }

    @Test
    fun `interrupted submission releases the caller while retaining the local hash`() {
        val entered = CountDownLatch(1)
        val pending = CompletableFuture<ClientResponse>()
        val outcome = CompletableFuture<Pair<Throwable?, Boolean>>()
        val caller = Thread {
            val error = runCatching {
                submitNexusTransaction(
                    hash, NexusFinalizeOptions(),
                    submit = {
                        entered.countDown()
                        pending
                    },
                    waitForStatus = { error("interrupted submission cannot start polling") },
                )
            }.exceptionOrNull()
            outcome.complete(error to Thread.currentThread().isInterrupted)
        }
        caller.start()
        try {
            assertTrue(entered.await(3, TimeUnit.SECONDS))
            caller.interrupt()
            val (error, interrupted) = outcome.get(3, TimeUnit.SECONDS)
            val failure = assertIs<NexusAppError>(error)
            assertEquals("submit_failed", failure.code)
            assertEquals(hash, failure.transactionHashHex)
            assertIs<InterruptedException>(failure.cause)
            assertTrue(interrupted)
            assertTrue(pending.isCancelled)
        } finally {
            pending.complete(accepted)
            caller.join(3_000)
        }
    }

    @Test
    fun `cancellation failure cannot replace an interrupted status read`() {
        val cleanup = IllegalStateException("cleanup failed")
        val pending = object : CompletableFuture<Map<String, Any>>() {
            override fun cancel(mayInterruptIfRunning: Boolean): Boolean = throw cleanup
        }
        val failure = try {
            assertFailsWith<NexusAppError> {
                submitNexusTransaction(
                    hash, NexusFinalizeOptions(pipelineStatusOptions = PipelineStatusOptions(timeoutMillis = null)),
                    submit = { CompletableFuture.completedFuture(accepted) },
                    waitForStatus = {
                        Thread.currentThread().interrupt()
                        pending
                    },
                )
            }.also { assertTrue(Thread.currentThread().isInterrupted) }
        } finally {
            Thread.interrupted()
            pending.complete(applied)
        }
        assertEquals("status_wait_failed", failure.code)
        assertEquals(hash, failure.transactionHashHex)
        assertIs<InterruptedException>(failure.cause)
        assertSame(cleanup, failure.cause!!.suppressed.single())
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
