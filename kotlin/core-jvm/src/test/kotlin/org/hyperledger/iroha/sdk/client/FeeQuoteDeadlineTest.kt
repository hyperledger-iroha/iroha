package org.hyperledger.iroha.sdk.client

import java.time.Duration
import java.util.concurrent.CancellationException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertSame
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.transport.TransportRequest
import org.hyperledger.iroha.sdk.client.transport.TransportResponse
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Test

/** Advance the monotonic clock inside callbacks before the scheduler can fire the deadline. */
class FeeQuoteDeadlineTest {
    private val deadlines = Executors.newSingleThreadScheduledExecutor()
    private val retries = Executors.newSingleThreadScheduledExecutor()
    private val budget = Duration.ofSeconds(10)
    private var now = 0L
    private val signed = TransportRequest.builder().setMethod("POST").build()
    private val ok = TransportResponse.builder().setStatusCode(200)
        .setNetworkProvenance(signed.uri, redirected = false).build()
    private val requests = mutableListOf<TransportRequest>()

    @AfterEach fun close() {
        retries.shutdownNow()
        deadlines.shutdownNow()
    }

    private fun operation(
        freshAuthentication: Boolean = true,
        timeout: Duration = budget,
        sign: () -> Unit = {},
        observe: (TransportRequest) -> Unit = {},
        execute: () -> CompletableFuture<TransportResponse> = { CompletableFuture.completedFuture(ok) },
        consume: (TransportResponse) -> Unit = {},
    ) = FeeQuoteRetryV1(
        deadlines, retries, timeout, freshAuthentication,
        request = { sign(); signed },
        beforeDispatch = observe,
        execute = { requests.add(it); execute() },
        consume = { request, response ->
            assertSame(signed, request)
            consume(response)
            response.statusCode
        },
        failed = { _, _ -> },
        nanoTime = { now },
    )

    private fun failure(operation: FeeQuoteRetryV1<Int>) =
        assertFailsWith<ExecutionException> { operation.start().get(2, TimeUnit.SECONDS) }.cause

    @Test fun `signing consumes the request budget`() {
        val operation = operation(sign = { now = Duration.ofSeconds(6).toNanos() })
        assertEquals(200, operation.start().get(2, TimeUnit.SECONDS))
        assertEquals(Duration.ofSeconds(4), requests.single().timeout)
    }

    @Test fun `HTTP gets only the budget left after the request observer`() {
        val operation = operation(observe = { request ->
            assertSame(signed, request)
            now += Duration.ofSeconds(6).toNanos()
        })
        assertEquals(200, operation.start().get(2, TimeUnit.SECONDS))
        assertEquals(Duration.ofSeconds(4), requests.single().timeout)
    }

    @Test fun `a signer or request observer that uses the whole budget stops dispatch`() {
        assertIs<TimeoutException>(failure(operation(sign = { now += budget.toNanos() })))
        assertIs<TimeoutException>(failure(operation(observe = { now += budget.toNanos() })))
        assertTrue(requests.isEmpty())
    }

    @Test fun `request observer cancellation stops dispatch`() {
        lateinit var operation: FeeQuoteRetryV1<Int>
        operation = operation(observe = { operation.result.cancel(false) })
        assertTrue(operation.start().isCancelled)
        assertTrue(requests.isEmpty())
    }

    @Test fun `transport admitted after the deadline is cancelled`() {
        val pending = CompletableFuture<TransportResponse>()
        assertIs<TimeoutException>(failure(operation(execute = { now += budget.toNanos(); pending })))
        assertTrue(pending.isCancelled)
    }

    @Test fun `cancellation does not wait for the transport to return its future`() {
        val pending = CompletableFuture<TransportResponse>()
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val operation = operation(execute = {
            entered.countDown()
            check(release.await(5, TimeUnit.SECONDS))
            pending
        })
        val dispatch = retries.submit { operation.start() }
        try {
            assertTrue(entered.await(2, TimeUnit.SECONDS))
            val cancelled = CompletableFuture.supplyAsync { operation.result.cancel(false) }
            assertTrue(cancelled.get(2, TimeUnit.SECONDS))
        } finally {
            release.countDown()
        }
        dispatch.get(2, TimeUnit.SECONDS)
        assertTrue(pending.isCancelled)
    }

    @Test fun `completed response cannot publish a late quote`() {
        assertIs<TimeoutException>(failure(operation(consume = { now += budget.toNanos() })))
        assertEquals(1, requests.size)
    }

    @Test fun `late asynchronous success is discarded before notifying observers`() {
        val pending = CompletableFuture<TransportResponse>()
        var consumed = false
        val future = operation(execute = { pending }, consume = { consumed = true }).start()
        now += budget.toNanos()
        pending.complete(ok)
        assertIs<TimeoutException>(assertFailsWith<ExecutionException> { future.get(2, TimeUnit.SECONDS) }.cause)
        assertFalse(consumed)
    }

    @Test fun `retry signing past deadline preserves the original capacity error`() {
        val capacity = ToriiApiException(429, null, "capacity", null, null)
        val busy = TransportResponse.builder().setStatusCode(429).build()
        val operation = operation(
            sign = { if (requests.isNotEmpty()) now = budget.toNanos() },
            execute = { CompletableFuture.completedFuture(if (requests.size == 1) busy else ok) },
            consume = { if (it.statusCode == 429) throw capacity },
        )
        assertSame(capacity, failure(operation))
        assertEquals(1, requests.size)
    }

    @Test fun `a blocked retry times out with its capacity error before dispatch returns`() {
        val capacity = ToriiApiException(429, null, "capacity", null, null)
        val busy = TransportResponse.builder().setStatusCode(429).build()
        val blocked = CountDownLatch(1)
        val release = CountDownLatch(1)
        val pending = CompletableFuture<TransportResponse>()
        val quote = operation(
            timeout = Duration.ofSeconds(1),
            execute = {
                if (requests.size == 1) CompletableFuture.completedFuture(busy) else {
                    blocked.countDown()
                    check(release.await(8, TimeUnit.SECONDS))
                    pending
                }
            },
            consume = { if (it.statusCode == 429) throw capacity },
        ).start()
        try {
            assertTrue(blocked.await(3, TimeUnit.SECONDS))
            val error = assertFailsWith<ExecutionException> { quote.get(3, TimeUnit.SECONDS) }
            assertSame(capacity, error.cause)
        } finally {
            release.countDown()
        }
        assertFailsWith<CancellationException> { pending.get(3, TimeUnit.SECONDS) }
        assertEquals(2, requests.size)
    }

    @Test fun `an observer capacity error on a successful response cannot trigger a retry`() {
        val unrelated = ToriiApiException(429, null, "observer failure", null, null)
        val operation = operation(consume = { throw unrelated })
        assertSame(unrelated, failure(operation))
        assertEquals(1, requests.size)
    }

    @Test fun `an actual capacity response retries and accepts an on-time quote`() {
        val busy = TransportResponse.builder().setStatusCode(429).build()
        var signedCount = 0
        val operation = operation(
            sign = { signedCount++ },
            execute = { CompletableFuture.completedFuture(if (requests.size == 1) busy else ok) },
            consume = { if (it.statusCode == 429) throw ToriiApiException(429, null, "capacity", null, null) },
        )
        assertEquals(200, operation.start().get(3, TimeUnit.SECONDS))
        assertEquals(2, signedCount)
        assertEquals(2, requests.size)
    }

    @Test fun `a redirected quote cannot supply a price or trigger a new signature`() {
        for (status in listOf(200, 429)) {
            val reply = TransportResponse.builder().setStatusCode(status)
                .setNetworkProvenance(signed.uri, redirected = true).build()
            val operation = operation(
                execute = { CompletableFuture.completedFuture(if (requests.size == 1) reply else ok) },
                consume = { if (it.statusCode == 429) throw ToriiApiException(429, null, "capacity", null, null) },
            )
            assertIs<IllegalStateException>(failure(operation))
            assertEquals(1, requests.size)
            requests.clear()
        }
    }

    @Test fun `capacity at a different URI does not trigger another signed fee request`() {
        val reply = TransportResponse.builder().setStatusCode(429)
            .setNetworkProvenance(signed.uri.resolve("/other"), redirected = false).build()
        val operation = operation(
            execute = { CompletableFuture.completedFuture(if (requests.size == 1) reply else ok) },
            consume = { if (it.statusCode == 429) throw ToriiApiException(429, null, "capacity", null, null) },
        )
        assertIs<IllegalStateException>(failure(operation))
        assertEquals(1, requests.size)
    }

    @Test fun `an explicit rejection cannot be accepted as a successful quote`() {
        val reply = TransportResponse.builder().setStatusCode(200)
            .addHeader("X-Iroha-Reject-Code", "queue_full").build()
        assertIs<IllegalStateException>(failure(operation(execute = { CompletableFuture.completedFuture(reply) })))
        assertEquals(1, requests.size)
    }

    @Test fun `explicit freshness disables retries on capacity responses`() {
        val busy = TransportResponse.builder().setStatusCode(429).build()
        val capacity = ToriiApiException(429, null, "capacity", null, null)
        val operation = operation(
            freshAuthentication = false,
            execute = { CompletableFuture.completedFuture(busy) },
            consume = { throw capacity },
        )
        assertSame(capacity, failure(operation))
        assertEquals(1, requests.size)
    }
}
