package org.hyperledger.iroha.sdk.client

import java.net.URI
import java.nio.charset.StandardCharsets
import java.security.KeyPairGenerator
import java.util.concurrent.CancellationException
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CompletionException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.hyperledger.iroha.sdk.client.transport.TransportRequest
import org.hyperledger.iroha.sdk.client.transport.TransportResponse
import org.hyperledger.iroha.sdk.telemetry.CrashTelemetryHandler
import org.hyperledger.iroha.sdk.telemetry.TelemetryOptions
import org.hyperledger.iroha.sdk.telemetry.TelemetryRecord
import org.hyperledger.iroha.sdk.telemetry.TelemetrySink
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.testing.TestNetworkIds
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue

/** Regression tests for client lifecycle and transport-safety defects. */
class ClientRuntimeSafetyTest {
    @Test
    fun crashTelemetryInstallsOneHandlerNoMatterHowOftenConfigsAreBuilt() {
        val original = Thread.getDefaultUncaughtExceptionHandler()
        val delegateCalls = AtomicInteger()
        Thread.setDefaultUncaughtExceptionHandler { _, _ -> delegateCalls.incrementAndGet() }
        try {
            val captures = AtomicInteger()
            val sink = object : TelemetrySink {
                override fun onRequest(record: TelemetryRecord) = Unit
                override fun onResponse(record: TelemetryRecord, response: ClientResponse) = Unit
                override fun onFailure(record: TelemetryRecord, error: Throwable) = Unit
                override fun emitSignal(signalId: String, fields: Map<String, Any>) {
                    if (signalId == "android.crash.report.capture") captures.incrementAndGet()
                }
            }
            val config = ClientConfig.builder()
                .setTelemetryOptions(TelemetryOptions(true))
                .setTelemetrySink(sink)
                .enableCrashTelemetryHandler()
                .build()
            config.toBuilder().build()
            HttpClientTransport.withDirectoryPendingQueue(config, java.nio.file.Files.createTempDirectory("queue"))

            val handler = assertIs<CrashTelemetryHandler>(Thread.getDefaultUncaughtExceptionHandler())
            handler.uncaughtException(Thread.currentThread(), IllegalStateException("boom"))

            assertEquals(1, captures.get(), "one crash is reported once")
            assertEquals(1, delegateCalls.get(), "the application handler still runs exactly once")
        } finally {
            Thread.setDefaultUncaughtExceptionHandler(original)
        }
    }

    @Test
    fun plaintextIsOnlyAllowedToLocalDevelopmentHostsAfterOptIn() {
        val credentials = mapOf(CanonicalRequestSigner.HEADER_ACCOUNT to "alice@wonderland")
        for (host in listOf("localhost", "LOCALHOST", "node.localhost", "127.0.0.1", "127.255.0.9", "[::1]", "10.0.0.1")) {
            assertTrue(TransportSecurity.isLocalDevelopmentHost(host), host)
            val uri = URI("http://$host:8080/v1/domains/query")
            TransportSecurity.requireHttpRequestAllowed("test", uri, uri, credentials, null, allowLocalDevelopmentHttp = true)
            assertFailsWith<IllegalArgumentException>(host) {
                TransportSecurity.requireHttpRequestAllowed("test", uri, uri, credentials, null)
            }
        }
        for (host in listOf("torii.example", "127.0.0.1.example", "128.0.0.1", "11.0.0.1", "localhost.example")) {
            assertFalse(TransportSecurity.isLocalDevelopmentHost(host), host)
            val uri = URI("http://$host/v1/domains/query")
            assertFailsWith<IllegalArgumentException>(host) {
                TransportSecurity.requireHttpRequestAllowed("test", uri, uri, credentials, null, allowLocalDevelopmentHttp = true)
            }
        }
        val anonymous = URI("http://torii.example/v1/domains/query")
        TransportSecurity.requireHttpRequestAllowed("test", anonymous, anonymous, emptyMap(), null)
    }

    @Test
    fun explicitCanonicalNoncesAreSingleUse() {
        val keys = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        val signer = RequestSigner.ed25519(keys.private)
        val uri = URI("https://torii.example/v1/domains/query")
        val networkId = TestNetworkIds.canonical()

        val fixed = ToriiCanonicalRequestAuth("alice@wonderland", signer, 1_700_000_000_000L, "nonce-1", TestEd25519Keys.rawPublicKey(keys.public))
        assertTrue(fixed.hasExplicitFreshness)
        assertEquals("nonce-1", fixed.headers(networkId, "POST", uri, ByteArray(0))[CanonicalRequestSigner.HEADER_NONCE])
        assertFailsWith<IllegalStateException> { fixed.headers(networkId, "POST", uri, ByteArray(0)) }

        val fresh = ToriiCanonicalRequestAuth("alice@wonderland", signer, TestEd25519Keys.rawPublicKey(keys.public))
        val first = fresh.headers(networkId, "POST", uri, ByteArray(0))
        val second = fresh.headers(networkId, "POST", uri, ByteArray(0))
        assertNotEquals(first[CanonicalRequestSigner.HEADER_NONCE], second[CanonicalRequestSigner.HEADER_NONCE])

        assertFailsWith<IllegalArgumentException> { ToriiCanonicalRequestAuth("alice@wonderland", signer, 1L, null, TestEd25519Keys.rawPublicKey(keys.public)) }
        assertFailsWith<IllegalArgumentException> { ToriiCanonicalRequestAuth("alice@wonderland", signer, -1L, "n", TestEd25519Keys.rawPublicKey(keys.public)) }
    }

    @Test
    fun statusPollingRequiresScopedJsonAbsenceAndTheRequestedDestination() {
        val hash = "ab".repeat(32)
        val miss = statusMiss(hash)
        val applied = """{"hash":"$hash","status":{"kind":"Applied","block_height":5},"scope":"global","resolved_from":"state"}"""
        fun read(
            status: Int,
            body: String,
            contentTypes: List<String> = listOf("application/json"),
            redirected: Boolean = false,
            changeScope: Boolean = false,
            rejectCode: String? = null,
            includeLength: Boolean = false,
        ): Map<String, Any> {
            val bytes = body.toByteArray()
            val executor = object : HttpTransportExecutor {
                override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
                    val uri = if (changeScope) URI(request.uri.toString().replace("scope=global", "scope=local"))
                        else request.uri
                    val response = TransportResponse.builder()
                        .setStatusCode(status)
                        .setBody(bytes)
                        .setHeaders(mapOf("content-type" to contentTypes))
                        .setNetworkProvenance(uri, redirected)
                        .apply { if (rejectCode != null) addHeader("X-Iroha-Reject-Code", rejectCode) }
                        .apply { if (includeLength) addHeader("Content-Length", bytes.size.toString()) }
                        .build()
                    return CompletableFuture.completedFuture(response)
                }
            }
            return HttpClientTransport(executor, ClientConfig.builder().build()).use { client ->
                client.waitForTransactionStatus(hash, PipelineStatusOptions(maxAttempts = 1, timeoutMillis = null)).join()
            }
        }
        val absent = assertFailsWith<CompletionException> {
            read(404, miss.padEnd(4096), listOf("application/json; charset=utf-8"))
        }
        assertEquals(1, assertIs<TransactionTimeoutException>(absent.cause).attempts)
        TransactionFinality.requireApplied(read(200, applied), hash)
        TransactionFinality.requireApplied(read(200, "\r\n$applied\t ", includeLength = true), hash)
        TransactionFinality.requireApplied(read(200, applied, listOf("application/json; charset=utf-8")), hash)
        for (code in listOf("capacity", "")) {
            val conflict = assertFailsWith<CompletionException> { read(200, applied, rejectCode = code) }
            assertIs<IllegalStateException>(conflict.cause)
        }
        val taggedMiss = assertFailsWith<CompletionException> {
            read(404, miss, rejectCode = "pipeline_transaction_status_not_found", includeLength = true)
        }
        assertEquals(1, assertIs<TransactionTimeoutException>(taggedMiss.cause).attempts)
        for (invalid in listOf(
            "", "{}", miss.padEnd(4097), statusMiss("cd".repeat(32)),
            miss.replace("global", "local"), miss.replaceFirst("pipeline_transaction_status_not_found", "not_found"),
            miss.replace("\"message\"", "\"unknown\""), miss.replace("\"hash\"", "\"extra\":1,\"hash\""),
            miss.replace("\"scope\"", "\"scope\":\"local\",\"scope\""),
        )) {
            val error = assertFailsWith<CompletionException> { read(404, invalid) }
            assertIs<IllegalStateException>(error.cause)
        }
        for ((code, body) in listOf(404 to miss, 200 to applied)) {
            for (types in listOf(
                emptyList(), listOf("text/plain"), listOf("application/x-norito"),
                listOf("application/json", "application/json"), listOf("application/json, text/html"),
            )) {
                val error = assertFailsWith<CompletionException> { read(code, body, types) }
                assertIs<IllegalStateException>(error.cause)
            }
            val redirected = assertFailsWith<CompletionException> { read(code, body, redirected = true) }
            assertIs<IllegalStateException>(redirected.cause)
            val changed = assertFailsWith<CompletionException> { read(code, body, changeScope = true) }
            assertIs<IllegalStateException>(changed.cause)
        }
    }

    private fun statusMiss(hash: String): String =
        """{"code":"pipeline_transaction_status_not_found","message":"No transaction status is available for the exact requested hash and scope.","details":{"pipeline_transaction_status_not_found":{"hash":"$hash","scope":"global"}}}"""

    @Test
    fun statusPollingRejectsConflictingAbsenceHeadersBeforeObservingAMiss() {
        val hash = "ab".repeat(32)
        for (codes in listOf(
            listOf("route_unavailable"), listOf(""),
            listOf("pipeline_transaction_status_not_found", "route_unavailable"),
            List(2) { "pipeline_transaction_status_not_found" },
        )) {
            assertInvalidStatus<IllegalStateException>(hash, 404, statusMiss(hash), mapOf("X-Iroha-Reject-Code" to codes))
        }
    }

    @Test
    fun statusPollingRequiresCompleteJsonBeforeCountingAnObservation() {
        val hash = "ab".repeat(32)
        val applied = """{"hash":"$hash","status":{"kind":"Applied","block_height":7},"scope":"global","resolved_from":"state"}"""
        for ((code, body) in listOf(404 to statusMiss(hash), 200 to applied)) {
            val length = body.toByteArray().size
            for (declared in listOf(listOf((length + 1).toString()), List(2) { length.toString() })) {
                assertInvalidStatus<IllegalArgumentException>(hash, code, body, mapOf("Content-Length" to declared))
            }
        }
    }

    @Test
    fun statusPollingRejectsNonJsonWhitespaceAroundApplied() {
        val hash = "ab".repeat(32)
        val applied = """{"hash":"$hash","status":{"kind":"Applied","block_height":7},"scope":"global","resolved_from":"state"}"""
        for (whitespace in listOf("\u000b", "\u00a0", "\u2007")) {
            assertInvalidStatus<IllegalStateException>(hash, 200, "$whitespace$applied$whitespace")
        }
    }

    private inline fun <reified E : Throwable> assertInvalidStatus(
        hash: String,
        code: Int,
        body: String,
        headers: Map<String, List<String>> = emptyMap(),
    ) {
        var observations = 0
        val options = PipelineStatusOptions(maxAttempts = 1, observer = { _, _, _ -> observations++ })
        val response = TransportResponse.builder().setStatusCode(code)
            .setHeaders(headers).addHeader("Content-Type", "application/json")
            .setBody(body.toByteArray()).build()
        val backend = object : HttpTransportExecutor {
            override fun execute(request: TransportRequest) = CompletableFuture.completedFuture(response)
        }
        HttpClientTransport(backend, ClientConfig.builder().build()).use { client ->
            val failure = assertFailsWith<CompletionException> { client.waitForTransactionStatus(hash, options).join() }
            assertIs<E>(failure.cause)
            assertEquals(0, observations)
        }
    }

    @Test
    fun cancellationDuringStatusTelemetryStopsTheStatusCallback() {
        lateinit var wait: CompletableFuture<Map<String, Any>>
        val sink = object : TelemetrySink {
            override fun onRequest(record: TelemetryRecord) = Unit
            override fun onResponse(record: TelemetryRecord, response: ClientResponse) = Unit
            override fun onFailure(record: TelemetryRecord, error: Throwable) = Unit
            override fun emitSignal(signalId: String, fields: Map<String, Any>) {
                if (signalId == "android.torii.pipeline.status") wait.cancel(false)
            }
        }
        val config = ClientConfig.builder().setTelemetryOptions(TelemetryOptions(true)).setTelemetrySink(sink).build()
        val pending = CompletableFuture<TransportResponse>()
        val executor = object : HttpTransportExecutor {
            override fun execute(request: TransportRequest) = pending
        }
        val hash = "ab".repeat(32)
        var observations = 0
        val options = PipelineStatusOptions(timeoutMillis = null, observer = { _, _, _ -> observations++ })
        HttpClientTransport(executor, config).use { client ->
            wait = client.waitForTransactionStatus(hash, options)
            pending.complete(TransportResponse.builder().setStatusCode(200)
                .addHeader("Content-Type", "application/json")
                .setBody("""{"hash":"$hash","status":{"kind":"Applied","block_height":7},"scope":"global","resolved_from":"state"}""".toByteArray())
                .build())
            assertTrue(wait.isCancelled)
            assertEquals(0, observations)
        }
    }

    @Test
    fun sponsorProgramReadChecksBothSuccessAndNotFoundDestinations() {
        val uri = URI("https://torii.example:443/api/v1/fee-sponsor-programs/by-id")
        fun checkRead(status: Int, destination: URI, redirected: Boolean = false, rejection: String? = null) {
            TransportResponse.builder()
                .setStatusCode(status)
                .setNetworkProvenance(destination, redirected)
                .apply { if (rejection != null) addHeader("X-Iroha-Reject-Code", rejection) }
                .build()
                .requireTransactionRead(uri, "fee sponsor program lookup")
        }
        for (status in listOf(200, 404)) {
            checkRead(status, uri)
            checkRead(status, URI("https://torii.example${uri.path}"))
            assertFailsWith<IllegalStateException> { checkRead(status, uri, redirected = true) }
            assertFailsWith<IllegalStateException> { checkRead(status, uri.resolve("/other")) }
        }
        checkRead(404, uri, rejection = "fee_sponsor_program_not_found")
        assertFailsWith<IllegalStateException> { checkRead(200, uri, rejection = "capacity") }
    }

    @Test
    fun statusPollingWithZeroIntervalReleasesCallerAndCompletionThreadForCancellation() {
        val hash = "ab".repeat(32)
        val missing = TransportResponse.builder()
            .setStatusCode(404)
            .addHeader("Content-Type", "application/json")
            .setBody(statusMiss(hash).toByteArray())
            .build()
        for (immediate in listOf(true, false)) {
            val first = CompletableFuture<TransportResponse>()
            if (immediate) first.complete(missing)
            val retry = CompletableFuture<TransportResponse>()
            val retryThread = CompletableFuture<Thread>()
            val releaseRetry = CountDownLatch(1)
            val polls = AtomicInteger()
            val executor = object : HttpTransportExecutor {
                override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
                    if (polls.incrementAndGet() == 1) return first
                    retryThread.complete(Thread.currentThread())
                    check(releaseRetry.await(3, TimeUnit.SECONDS))
                    return retry
                }
            }
            val config = ClientConfig.builder().setBaseUri(URI("https://torii.example")).build()
            HttpClientTransport(executor, config).use { client ->
                val wait = client.waitForTransactionStatus(hash, PipelineStatusOptions(0L, null))
                if (!immediate) first.complete(missing)

                // Cancel while the scheduler is inside execute, before it can register the retry future.
                try {
                    assertNotEquals(Thread.currentThread(), retryThread.get(3, TimeUnit.SECONDS))
                    assertTrue(wait.cancel(false))
                } finally {
                    releaseRetry.countDown()
                }
                assertFailsWith<CancellationException> { retry.get(3, TimeUnit.SECONDS) }
                assertEquals(2, polls.get())
            }
        }
    }

    @Test
    fun statusPollingWithZeroIntervalAndSynchronousTransportDoesNotRecurse() {
        val hash = "a".repeat(63) + "b"
        val pending = 20_000
        val polls = AtomicInteger()
        val missing = TransportResponse.builder()
            .setStatusCode(404)
            .addHeader("Content-Type", "application/json")
            .setBody(statusMiss(hash).toByteArray())
            .build()
        val executor = object : HttpTransportExecutor {
            override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
                val poll = polls.incrementAndGet()
                val response = if (poll <= pending) {
                    missing
                } else {
                    TransportResponse.builder()
                        .setStatusCode(200)
                        .addHeader("Content-Type", "application/json")
                        .setBody(
                            """{"hash":"$hash","status":{"kind":"Applied","block_height":5},"scope":"global","resolved_from":"state"}"""
                                .toByteArray(StandardCharsets.UTF_8),
                        )
                        .build()
                }
                return CompletableFuture.completedFuture(response)
            }
        }
        val config = ClientConfig.builder().setBaseUri(URI("https://torii.example")).build()
        val status = HttpClientTransport(executor, config).use { client ->
            client.waitForTransactionStatus(hash, PipelineStatusOptions(0L, null, null, null)).join()
        }

        assertEquals(pending + 1, polls.get())
        assertEquals("state", status["resolved_from"])
    }
}
