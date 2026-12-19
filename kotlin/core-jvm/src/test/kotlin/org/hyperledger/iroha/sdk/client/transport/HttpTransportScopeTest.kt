package org.hyperledger.iroha.sdk.client.transport

import java.io.ByteArrayInputStream
import java.io.IOException
import java.net.URI
import java.util.concurrent.CancellationException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.hyperledger.iroha.sdk.client.AmbiguousTransactionSubmissionException
import org.hyperledger.iroha.sdk.client.ClientConfig
import org.hyperledger.iroha.sdk.client.ClientObserver
import org.hyperledger.iroha.sdk.client.ClientResponse
import org.hyperledger.iroha.sdk.client.HttpClientTransport
import org.hyperledger.iroha.sdk.client.HttpTransportExecutor
import org.hyperledger.iroha.sdk.client.PipelineStatusOptions
import org.hyperledger.iroha.sdk.client.TransactionTimeoutException
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertFailsWith
import kotlin.test.assertIs
import kotlin.test.assertSame
import kotlin.test.assertTrue

class HttpTransportScopeTest {
    @Test
    fun owningClientCancelsPendingCallsAndClosesTransferredBackendExactlyOnce() {
        val backend = DeferredBackend()
        val client = HttpClientTransport.createOwned(backend, ClientConfig.builder().setBaseUri(URI("https://example.test/")).build())
        val pending = client.getBridgeFinalityBundleJson(1)
        client.close()
        client.close()
        assertTrue(pending.isCompletedExceptionally)
        assertTrue(backend.responses.single().isCancelled)
        assertEquals(1, backend.closes)
        assertFailsWith<java.util.concurrent.ExecutionException> { client.getBridgeFinalityBundleJson(1).get(1, TimeUnit.SECONDS) }
        assertEquals(1, backend.responses.size)
    }

    @Test
    fun clientsCancelOnlyTheirOwnCallsOnASharedBackend() {
        val backend = DeferredBackend()
        val first = HttpTransportScope.create(backend)
        val second = HttpTransportScope.create(backend)
        val a = first.execute(request())
        val b = second.execute(request())
        first.close()
        first.close()
        assertTrue(a.isCancelled)
        assertTrue(backend.responses[0].isCancelled)
        assertFalse(b.isDone)
        assertFalse(backend.responses[1].isCancelled)
        assertEquals(0, backend.closes)
        backend.responses[1].complete(response())
        assertEquals(200, b.get(1, TimeUnit.SECONDS).statusCode)
        assertFailsWith<java.util.concurrent.ExecutionException> {
            first.execute(request()).get(1, TimeUnit.SECONDS)
        }
        assertEquals(2, backend.responses.size)
        second.close()
        assertEquals(0, backend.closes)
    }

    @Test
    fun ownerClosesItsBackendExactlyOnce() {
        val backend = DeferredBackend()
        val scope = HttpTransportScope.own(backend)
        scope.execute(request())
        scope.close()
        scope.close()
        assertEquals(1, backend.closes)
        assertTrue(backend.responses.single().isCancelled)
    }

    @Test
    fun cancellationPropagatesWithoutClosingTheClient() {
        val backend = DeferredBackend()
        HttpTransportScope.create(backend).use { scope ->
            val pending = scope.execute(request())
            assertTrue(pending.cancel(false))
            assertTrue(backend.responses.single().isCancelled)
            val next = scope.execute(request())
            backend.responses.last().complete(response())
            assertEquals(200, next.get(1, TimeUnit.SECONDS).statusCode)
        }
    }

    @Test
    fun closeDuringBackendAdmissionCancelsTheLateFuture() {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val upstream = CompletableFuture<TransportResponse>()
        val backend = object : HttpTransportExecutor {
            override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
                entered.countDown()
                check(release.await(5, TimeUnit.SECONDS))
                return upstream
            }
        }
        val thread = Executors.newSingleThreadExecutor()
        try {
            val scope = HttpTransportScope.create(backend)
            val task = thread.submit<CompletableFuture<TransportResponse>> { scope.execute(request()) }
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            scope.close()
            release.countDown()
            assertTrue(task.get(5, TimeUnit.SECONDS).isCancelled)
            assertTrue(upstream.isCancelled)
        } finally { release.countDown(); thread.shutdownNow() }
    }

    @Test
    fun streamOwnershipSurvivesDeliveryAndClosingOneClient() {
        val backend = StreamingBackend()
        val first = HttpTransportScope.create(backend)
        val second = HttpTransportScope.create(backend)
        val a = (first as StreamingTransportExecutor).openStream(request()).get()
        val b = (second as StreamingTransportExecutor).openStream(request()).get()
        assertEquals(0, backend.streamCloses)
        first.close()
        assertEquals(1, backend.streamCloses)
        assertFailsWith<java.io.IOException> { a.body.read() }
        assertEquals(42, b.body.read())
        b.body.close()
        assertEquals(2, backend.streamCloses)
        second.close()
        assertEquals(2, backend.streamCloses)
        assertEquals(0, backend.closes)
    }

    @Test
    fun aBufferedBackendDoesNotPretendToSupportStreaming() {
        HttpTransportScope.create(DeferredBackend()).use { scope ->
            assertFalse(scope is StreamingTransportExecutor)
        }
    }

    @Test
    fun oneFailingStreamDisposalCannotLeaveOtherStreamsOrOwnedBackendOpen() {
        var disposed = 0
        var backendClosed = false
        val backend = object : HttpTransportExecutor, StreamingTransportExecutor {
            override fun execute(request: TransportRequest) = CompletableFuture.completedFuture(response())
            override fun openStream(request: TransportRequest) = CompletableFuture.completedFuture(
                TransportStreamResponse(200, null, "OK", emptyMap(), Runnable {
                    disposed++
                    if (disposed == 1) throw IllegalStateException("injected disposal failure")
                }),
            )
            override fun close() { backendClosed = true }
        }
        val scope = HttpTransportScope.own(backend)
        val streaming = scope as StreamingTransportExecutor
        streaming.openStream(request()).get()
        streaming.openStream(request()).get()
        assertFailsWith<IllegalStateException> { scope.close() }
        assertEquals(2, disposed)
        assertTrue(backendClosed)
        scope.close()
        assertEquals(2, disposed)
    }

    @Test
    fun scheduledPollHonorsDeadlineWhileRetryOrObserverIsBlocked() {
        val hash = "ab".repeat(32)
        val timeoutMs = 500L
        val queued = TransportResponse.builder().setStatusCode(200).addHeader("Content-Type", "application/json").setBody(
            """{"hash":"$hash","status":{"kind":"Queued"},"scope":"global","resolved_from":"queue"}""".toByteArray(),
        ).build()
        for (stage in listOf("dispatch", "request", "status", "response", "failure")) {
            var calls = 0
            val blocked = CountDownLatch(1)
            val release = CountDownLatch(1)
            val lateResponse = CompletableFuture<TransportResponse>()
            fun overrun() {
                blocked.countDown()
                check(release.await(8, TimeUnit.SECONDS))
            }
            val backend = object : HttpTransportExecutor {
                override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
                    if (++calls == 2) {
                        if (stage == "dispatch") {
                            overrun()
                            return lateResponse
                        }
                        if (stage == "failure") return CompletableFuture<TransportResponse>().also {
                            it.completeExceptionally(IOException("connection reset"))
                        }
                        if (stage == "response") return CompletableFuture.completedFuture(
                            TransportResponse.builder().setStatusCode(503).build(),
                        )
                    }
                    return CompletableFuture.completedFuture(queued)
                }
            }
            val observer = object : ClientObserver {
                override fun onRequest(request: TransportRequest) {
                    if (calls == 1 && stage == "request") {
                        overrun()
                        throw IOException("request observer failed")
                    }
                }
                override fun onResponse(request: TransportRequest, response: ClientResponse) {
                    if (calls == 2 && stage == "response") overrun()
                }
                override fun onFailure(request: TransportRequest, error: Throwable) {
                    if (stage == "failure") overrun()
                }
            }
            val interval = if (stage == "dispatch") 0L else 1L
            val options = PipelineStatusOptions(intervalMillis = interval, timeoutMillis = timeoutMs, observer = { _, _, attempt ->
                if (attempt == 2 && stage == "status") {
                    overrun()
                    throw IOException("status observer failed")
                }
            })
            HttpClientTransport(backend, ClientConfig.builder().addObserver(observer).build()).use { client ->
                val result = client.waitForTransactionStatus(hash, options)
                try {
                    assertTrue(blocked.await(3, TimeUnit.SECONDS), stage)
                    val error = assertFailsWith<ExecutionException>(stage) { result.get(3, TimeUnit.SECONDS) }
                    val timeout = assertIs<TransactionTimeoutException>(error.cause, stage)
                    assertEquals(hash, timeout.hashHex)
                    assertEquals(if (stage == "status") 2 else 1, timeout.attempts)
                    assertEquals(if (stage == "request") 1 else 2, calls)
                } finally {
                    release.countDown()
                }
                if (stage == "dispatch") {
                    assertFailsWith<CancellationException> { lateResponse.get(3, TimeUnit.SECONDS) }
                }
            }
        }
    }

    @Test
    fun closeStopsABlockedRetryAndCancelsItsLateResponse() {
        val entered = CountDownLatch(1)
        val interrupted = CountDownLatch(1)
        val release = CountDownLatch(1)
        val backend = object : DeferredBackend() {
            override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
                val pending = super.execute(request)
                if (responses.size == 2) {
                    entered.countDown()
                    try {
                        check(release.await(8, TimeUnit.SECONDS))
                    } catch (_: InterruptedException) {
                        interrupted.countDown()
                    }
                }
                return pending
            }
        }
        val hash = "ab".repeat(32)
        HttpClientTransport(backend, ClientConfig.builder().build()).use { client ->
            val wait = client.waitForTransactionStatus(hash, PipelineStatusOptions(intervalMillis = 0))
            backend.responses.single().complete(
                TransportResponse.builder().setStatusCode(200).addHeader("Content-Type", "application/json").setBody(
                    """{"hash":"$hash","status":{"kind":"Queued"},"scope":"global","resolved_from":"queue"}""".toByteArray(),
                ).build(),
            )
            try {
                assertTrue(entered.await(3, TimeUnit.SECONDS))
                client.close()
                assertTrue(wait.isCancelled)
                assertTrue(interrupted.await(3, TimeUnit.SECONDS))
                assertFailsWith<CancellationException> { backend.responses.last().get(3, TimeUnit.SECONDS) }
                assertEquals(0, backend.closes)
            } finally {
                release.countDown()
            }
        }
    }

    @Test
    fun synchronousBackendFailureSettlesTheWaitWithoutADeadline() {
        for (cause in listOf(IOException("unavailable"), AssertionError("backend failed"))) {
            val backend = object : HttpTransportExecutor {
                override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> = throw cause
            }
            HttpClientTransport(backend, ClientConfig.builder().build()).use { client ->
                val result = client.waitForTransactionStatus("ab".repeat(32), PipelineStatusOptions(timeoutMillis = null))
                val error = assertFailsWith<ExecutionException> { result.get(3, TimeUnit.SECONDS) }
                assertSame(cause, error.cause)
            }
        }
    }

    @Test
    fun checkedRequestObserverFailureCompletesFirstAndSubsequentPolls() {
        val hash = "ab".repeat(32)
        for (failedAttempt in 1..2) {
            val backend = DeferredBackend()
            val cause = IOException("status request refused")
            var requests = 0
            val config = ClientConfig.builder().addObserver(object : ClientObserver {
                override fun onRequest(request: TransportRequest) {
                    if (++requests == failedAttempt) throw cause
                }
            }).build()
            HttpClientTransport(backend, config).use { client ->
                val result = client.waitForTransactionStatus(
                    hash, PipelineStatusOptions(intervalMillis = 1, timeoutMillis = null),
                )
                if (failedAttempt == 2) {
                    backend.responses.single().complete(
                        TransportResponse.builder()
                            .setStatusCode(200)
                            .addHeader("Content-Type", "application/json")
                            .setBody(
                                """{"hash":"$hash","status":{"kind":"Queued"},"scope":"global","resolved_from":"queue"}"""
                                    .toByteArray(),
                            ).build(),
                    )
                }
                val failure = assertFailsWith<ExecutionException> { result.get(3, TimeUnit.SECONDS) }
                assertSame(cause, failure.cause)
                assertEquals(failedAttempt - 1, backend.responses.size)
            }
        }
    }

    @Test
    fun asynchronousStatusObserverErrorCompletesTheWait() {
        val backend = DeferredBackend()
        val hash = "ab".repeat(32)
        val cause = AssertionError("status observer failed")
        val options = PipelineStatusOptions(timeoutMillis = null, observer = { _, _, _ -> throw cause })
        HttpClientTransport(backend, ClientConfig.builder().build()).use { client ->
            val result = client.waitForTransactionStatus(hash, options)
            backend.responses.single().complete(
                TransportResponse.builder()
                    .setStatusCode(200)
                    .addHeader("Content-Type", "application/json")
                    .setBody(
                        """{"hash":"$hash","status":{"kind":"Applied","block_height":7},"scope":"global","resolved_from":"state"}"""
                            .toByteArray(),
                    ).build(),
            )
            val failure = assertFailsWith<ExecutionException> { result.get(3, TimeUnit.SECONDS) }
            assertSame(cause, failure.cause)
        }
    }

    @Test
    fun reconciliationPreservesTransportFailureWhenFailureObserverThrows() {
        val backend = DeferredBackend()
        val observerError = IOException("telemetry unavailable")
        var observed: Throwable? = null
        val config = ClientConfig.builder().addObserver(object : ClientObserver {
            override fun onFailure(request: TransportRequest, error: Throwable) {
                throw observerError
            }
        }).addObserver(object : ClientObserver {
            override fun onFailure(request: TransportRequest, error: Throwable) {
                observed = error
                throw error
            }
        }).build()
        HttpClientTransport(backend, config).use { client ->
            val result = client.waitForTransactionStatus("ab".repeat(32), PipelineStatusOptions(timeoutMillis = null))
            val cause = IOException("status connection reset")
            backend.responses.single().completeExceptionally(cause)
            val failure = assertFailsWith<ExecutionException> { result.get(3, TimeUnit.SECONDS) }
            assertSame(cause, failure.cause)
            assertSame(cause, observed)
            assertSame(observerError, cause.suppressed.single())
        }
    }

    @Test
    fun zeroPollingBudgetDoesNotDispatch() {
        val backend = DeferredBackend()
        HttpClientTransport(backend, ClientConfig.builder().build()).use { client ->
            val result = client.waitForTransactionStatus("ab".repeat(32), PipelineStatusOptions(timeoutMillis = 0))
            val error = assertFailsWith<ExecutionException> { result.get(1, TimeUnit.SECONDS) }
            assertEquals(0, assertIs<TransactionTimeoutException>(error.cause).attempts)
            assertTrue(backend.responses.isEmpty())
        }
    }

    @Test
    fun reconciliationTimesOutDuringAnOpenStatusRequest() {
        val backend = DeferredBackend()
        val hash = "ab".repeat(32)
        val ambiguous = AmbiguousTransactionSubmissionException(hash, 202, null, null, null)
        HttpClientTransport(backend, ClientConfig.builder().build()).use { client ->
            val result = ambiguous.reconcileWith(client, PipelineStatusOptions(timeoutMillis = 500))
            val error = assertFailsWith<ExecutionException> { result.get(3, TimeUnit.SECONDS) }
            val timeout = assertIs<TransactionTimeoutException>(error.cause)
            assertEquals(hash, timeout.hashHex)
            assertEquals(0, timeout.attempts)
            assertEquals(null, timeout.lastPayload)
            assertFailsWith<CancellationException> { backend.responses.single().get(1, TimeUnit.SECONDS) }
        }
    }

    @Test
    fun cachedAppliedDoesNotExtendThePollingDeadlineThroughTheNextInterval() {
        val backend = DeferredBackend()
        val hash = "ab".repeat(32)
        HttpClientTransport(backend, ClientConfig.builder().build()).use { client ->
            val result = client.waitForTransactionStatus(
                hash, PipelineStatusOptions(intervalMillis = 60_000, timeoutMillis = 500),
            )
            backend.responses.single().complete(
                TransportResponse.builder()
                    .setStatusCode(200)
                    .addHeader("Content-Type", "application/json")
                    .setBody(
                        """{"hash":"$hash","status":{"kind":"Applied","block_height":7},"scope":"global","resolved_from":"cache"}"""
                            .toByteArray(),
                    )
                    .build(),
            )
            val error = assertFailsWith<ExecutionException> { result.get(3, TimeUnit.SECONDS) }
            val timeout = assertIs<TransactionTimeoutException>(error.cause)
            assertEquals(1, timeout.attempts)
            assertEquals("cache", timeout.lastPayload?.get("resolved_from"))
            assertEquals(1, backend.responses.size)
        }
    }

    @Test
    fun cancellingOnePollReleasesOnlyItsOwnStatusRequest() {
        val backend = DeferredBackend()
        val options = PipelineStatusOptions(timeoutMillis = null)
        HttpClientTransport(backend, ClientConfig.builder().build()).use { client ->
            val first = client.waitForTransactionStatus("ab".repeat(32), options)
            val second = client.waitForTransactionStatus("cd".repeat(32), options)
            assertTrue(first.cancel(false))
            assertTrue(backend.responses.first().isCancelled)
            assertFalse(second.isDone)
            assertFalse(backend.responses.last().isDone)
            assertEquals(0, backend.closes)
        }
    }

    @Test
    fun clientFacadeCloseCancelsPollsAndKeepsInjectedBackendAvailable() {
        val backend = DeferredBackend()
        val config = ClientConfig.builder().setBaseUri(URI("http://localhost:8080")).build()
        val first = HttpClientTransport(backend, config)
        val second = HttpClientTransport(backend, config)
        val hash = "11".repeat(32)
        val a = first.waitForTransactionStatus(hash, null)
        val b = second.waitForTransactionStatus(hash, null)
        first.close()
        assertTrue(a.isCancelled)
        assertTrue(backend.responses[0].isCancelled)
        assertFalse(b.isDone)
        assertFalse(backend.responses[1].isCancelled)
        assertEquals(0, backend.closes)
        assertFailsWith<java.util.concurrent.ExecutionException> {
            first.waitForTransactionStatus(hash, null).get(1, TimeUnit.SECONDS)
        }
        second.close()
        assertTrue(b.isCancelled)
        assertTrue(backend.responses[1].isCancelled)
        assertEquals(0, backend.closes)
    }

    private open class DeferredBackend : HttpTransportExecutor {
        val responses = ArrayList<CompletableFuture<TransportResponse>>()
        var closes = 0
        override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> =
            CompletableFuture<TransportResponse>().also { responses.add(it) }
        override fun close() { closes++ }
    }

    private class StreamingBackend : DeferredBackend(), StreamingTransportExecutor {
        var streamCloses = 0
        override fun openStream(request: TransportRequest): CompletableFuture<TransportStreamResponse> =
            CompletableFuture.completedFuture(TransportStreamResponse(
                200, ByteArrayInputStream(byteArrayOf(42)), "OK", emptyMap(), Runnable { streamCloses++ },
            ))
    }

    private fun request(): TransportRequest = TransportRequest.builder().build()
    private fun response(): TransportResponse = TransportResponse(200, byteArrayOf(), "OK", emptyMap(), request().uri, false)
}
