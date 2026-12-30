// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.client

import java.net.URI
import java.security.KeyPairGenerator
import java.util.Locale
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CompletionException
import java.util.concurrent.TimeUnit
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import okhttp3.Cookie
import okhttp3.CookieJar
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.hyperledger.iroha.sdk.client.transport.OkHttpTransportExecutor
import org.hyperledger.iroha.sdk.client.transport.RequestReplayPolicy
import org.hyperledger.iroha.sdk.client.transport.TransportRequest
import org.hyperledger.iroha.sdk.client.transport.TransportResponse
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.testing.TestNetworkIds

class AnonymousBallotApiV1Test {
    private val base = URI.create("https://torii.example/api")
    private val envelope = ByteArray(1_024) { (it * 31 + 7).toByte() }
    private val scope = ByteArray(AnonymousBallotApiV1.SCOPE_BYTES) { 0xcd.toByte() }
    private val attemptId = ByteArray(AnonymousBallotApiV1.GOVERNANCE_ATTEMPT_ID_BYTES) { 0x5a }

    /** Every header a configured client could carry that must never reach the ballot route. */
    private val configuredHeaders = linkedMapOf(
        "X-API-Token" to "listener-secret",
        "Authorization" to "Bearer session",
        "Cookie" to "session=identifying",
        CanonicalRequestSigner.HEADER_ACCOUNT to "alice@universal",
        CanonicalRequestSigner.HEADER_SIGNATURE to "c2lnbmF0dXJl",
        "X-Iroha-Witness" to "d2l0bmVzcw",
        "X-Request-Id" to "correlate-me",
        "traceparent" to "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
    )

    @Test
    fun pathsCarryOneCanonicalLowercaseKey() {
        val expectedBoard = "/v1/gov/anonymous-ballots/boards/" + "cd".repeat(64)
        assertEquals(expectedBoard, AnonymousBallotApiV1.boardReadPath(scope))
        assertEquals(expectedBoard, AnonymousBallotApiV1.boardReadPath("cd".repeat(64)))
        val expectedAttempt = "/v1/gov/anonymous-ballots/attempts/" + "5a".repeat(32)
        assertEquals(expectedAttempt, AnonymousBallotApiV1.attemptReadPath(attemptId))
        assertEquals(expectedAttempt, AnonymousBallotApiV1.attemptReadPath("5a".repeat(32)))
        assertEquals("00ab5f0f", AnonymousBallotApiV1.lowerHex(byteArrayOf(0x00, 0xab.toByte(), 0x5f, 0x0f)))
        val mixed = ByteArray(32) { it.toByte() }
        assertEquals(
            "/v1/gov/anonymous-ballots/attempts/" +
                (0 until 32).joinToString("") { String.format(Locale.ROOT, "%02x", it) },
            AnonymousBallotApiV1.attemptReadPath(mixed),
        )

        for (size in listOf(0, 63, 65, 128)) {
            assertFailsWith<IllegalArgumentException> { AnonymousBallotApiV1.boardReadPath(ByteArray(size)) }
        }
        for (size in listOf(0, 31, 33, 64)) {
            assertFailsWith<IllegalArgumentException> { AnonymousBallotApiV1.attemptReadPath(ByteArray(size)) }
        }
        for (hex in listOf("cd".repeat(63) + "c", "cd".repeat(65), "CD".repeat(64), "cd".repeat(63) + "zz", "")) {
            assertFailsWith<IllegalArgumentException> { AnonymousBallotApiV1.boardReadPath(hex) }
        }
        for (hex in listOf("5a".repeat(31), "5a".repeat(33), "5A".repeat(32), "5a".repeat(31) + "g0", " " + "5a".repeat(31) + "5")) {
            assertFailsWith<IllegalArgumentException> { AnonymousBallotApiV1.attemptReadPath(hex) }
        }
    }

    @Test
    fun aBallotSubmissionCarriesNoneOfTheConfiguredCredentials() {
        val executor = StubExecutor(TransportResponse(202, ByteArray(0), "Accepted", emptyMap(), null, false))
        val observer = RecordingObserver()
        val keys = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        val config = ClientConfig.builder()
            .setBaseUri(base)
            .setLocalSigningContext(LocalSigningContext(TestNetworkIds.canonical()))
            .setCanonicalAuth(ToriiCanonicalRequestAuth("alice@universal", RequestSigner.ed25519(keys.private), TestEd25519Keys.rawPublicKey(keys.public)))
            .setDefaultHeaders(configuredHeaders)
            .addObserver(observer)
            .build()

        val accountExecutor = StubExecutor(null)
        HttpClientTransport(accountExecutor, config).use { transport ->
            assertFailsWith<IllegalArgumentException> {
                transport.newAnonymousBallotToriiClientV1(accountExecutor)
            }
            transport.newAnonymousBallotToriiClientV1(executor).use { client ->
                assertNull(client.submitAnonymousBallot(envelope).join())
                val submission = executor.requests.single()
                assertEquals("POST", submission.method)
                assertEquals("/api/v1/gov/anonymous-ballots", submission.uri.rawPath)
                val identity = mapOf("Accept-Encoding" to listOf("identity"))
                assertEquals(identity + ("Content-Type" to listOf("application/x-norito")), submission.headers)
                assertEquals(65_536L, submission.maximumErrorResponseBytes)
                assertContentEquals(envelope, submission.body)
                assertEquals(RequestReplayPolicy.ONE_SHOT, submission.replayPolicy)

                // Whole records must never identify the wallet to the peer.
                executor.next = noritoResponse(byteArrayOf(1, 2, 3))
                client.getAnonymousBallotBoard(scope).join()
                client.getAnonymousParliamentAttempt(attemptId).join()
                assertEquals(3, executor.requests.size)
                for (read in executor.requests.drop(1)) {
                    assertEquals(identity + ("Accept" to listOf("application/x-norito")), read.headers)
                    assertEquals(65_536L, read.maximumErrorResponseBytes)
                    assertTrue(read.body.isEmpty())
                }
            }
        }
        // No observer or telemetry hook ever saw a ballot request or response.
        assertTrue(accountExecutor.requests.isEmpty())
        assertEquals(0, observer.calls)
    }

    @Test
    fun borrowedOkHttpExecutorsCannotShareAccountConnectionsOrCarryCookies() {
        val account = OkHttpClient()
        val config = ClientConfig.builder().setBaseUri(base).build()
        OkHttpTransportExecutor(account).use { backend ->
            HttpClientTransport(backend, config).use { transport ->
                OkHttpTransportExecutor(account.newBuilder().build()).use { sharedPool ->
                    assertFailsWith<IllegalArgumentException> {
                        transport.newAnonymousBallotToriiClientV1(sharedPool)
                    }
                }
                OkHttpTransportExecutor.create().use { separate ->
                    transport.newAnonymousBallotToriiClientV1(separate).close()
                }
            }
        }
        val jar = object : CookieJar {
            override fun saveFromResponse(url: HttpUrl, cookies: List<Cookie>) = Unit
            override fun loadForRequest(url: HttpUrl): List<Cookie> = error("must refuse before dispatch")
        }
        OkHttpTransportExecutor(OkHttpClient.Builder().cookieJar(jar).build()).use { executor ->
            assertFailsWith<IllegalArgumentException> { client(executor) }
        }
    }

    @Test
    fun theWireSubmissionHasOnlyTheMediaTypeAndTransportFraming() {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(202))
            server.start()
            AnonymousBallotToriiClientV1.builder()
                .baseUri(server.url("/").toUri())
                .setAllowLocalDevelopmentHttp(true)
                .build()
                .use { client -> client.submitAnonymousBallot(envelope).get(10, TimeUnit.SECONDS) }
            val recorded = assertNotNull(server.takeRequest(10, TimeUnit.SECONDS))
            assertEquals("POST", recorded.method)
            assertEquals("/v1/gov/anonymous-ballots", recorded.path)
            assertEquals("application/x-norito", recorded.getHeader("Content-Type"))
            assertEquals("identity", recorded.getHeader("Accept-Encoding"))
            assertContentEquals(envelope, recorded.body.readByteArray())
            val names = recorded.headers.names().map { it.lowercase(Locale.ROOT) }.toSet()
            val transportFraming = setOf("host", "content-length", "connection", "accept-encoding", "user-agent")
            assertTrue((names - "content-type").all { it in transportFraming }, "unexpected headers $names")
            for (configured in configuredHeaders.keys) {
                assertFalse(configured.lowercase(Locale.ROOT) in names, configured)
            }
        }
    }

    @Test
    fun errorBufferLimitAppliesAtTransportBeforeReturningWholeRecords() {
        val payload = "x".repeat(65_537)
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(429).setHeader("Retry-After", "7").setBody(payload))
            server.enqueue(MockResponse().setResponseCode(503).setChunkedBody(payload, 8192))
            server.enqueue(MockResponse().setResponseCode(200).setBody(payload))
            server.start()
            val request = TransportRequest.builder()
                .setUri(server.url("/record").toUri())
                .setMethod("GET")
                .setMaximumResponseBytes(AnonymousBallotApiV1.ATTEMPT_MAX_BYTES.toLong())
                .setMaximumErrorResponseBytes(65_536)
                .build()
            OkHttpTransportExecutor.create().use { executor ->
                val refused = executor.execute(request).get(10, TimeUnit.SECONDS)
                assertEquals(429, refused.statusCode)
                assertEquals(listOf("7"), refused.headers["Retry-After"])
                assertTrue(refused.body.isEmpty())
                val chunked = executor.execute(request).get(10, TimeUnit.SECONDS)
                assertEquals(503, chunked.statusCode)
                assertTrue(chunked.body.isEmpty())
                val success = executor.execute(request).get(10, TimeUnit.SECONDS)
                assertContentEquals(payload.toByteArray(), success.body)
            }
        }
        for (invalid in listOf(0L, 11L)) {
            assertFailsWith<IllegalArgumentException> {
                TransportRequest.builder().setMaximumResponseBytes(10)
                    .setMaximumErrorResponseBytes(invalid).build()
            }
        }
    }

    @Test
    fun onlyExactLocalDevelopmentOriginsCanOptIntoHttp() {
        val executor = StubExecutor(TransportResponse(202, ByteArray(0), "", emptyMap(), null, false))
        for (host in listOf("localhost", "127.0.0.2", "[::1]", "10.0.2.2", "172.16.0.1", "172.31.255.255", "192.168.1.1")) {
            val uri = URI.create("http://$host:8080")
            client(executor, uri).use {
                assertFailsWith<IllegalArgumentException> { it.submitAnonymousBallot(envelope) }
            }
            client(executor, uri, allowLocalHttp = true).use { it.submitAnonymousBallot(envelope).join() }
        }
        val before = executor.requests.size
        for (host in listOf("node.localhost", "localhost.invalid", "127.0.0.01", "172.15.1.1", "172.32.0.1", "[::2]")) {
            client(executor, URI.create("http://$host:8080"), allowLocalHttp = true).use { api ->
                assertFailsWith<IllegalArgumentException> { api.submitAnonymousBallot(envelope) }
                assertFailsWith<IllegalArgumentException> { api.getAnonymousBallotBoard(scope) }
                assertFailsWith<IllegalArgumentException> { api.getAnonymousParliamentAttempt(attemptId) }
            }
        }
        assertEquals(before, executor.requests.size)
    }

    @Test
    fun submissionValidatesTheEnvelopeAndEndpointBeforeDispatch() {
        val executor = StubExecutor(TransportResponse(202, ByteArray(0), "Accepted", emptyMap(), null, false))
        client(executor).use { client ->
            assertFailsWith<IllegalArgumentException> { client.submitAnonymousBallot(ByteArray(0)) }
            assertFailsWith<IllegalArgumentException> {
                client.submitAnonymousBallot(ByteArray(AnonymousBallotApiV1.ENVELOPE_MAX_BYTES + 1))
            }
            assertTrue(executor.requests.isEmpty())
            client.submitAnonymousBallot(ByteArray(AnonymousBallotApiV1.ENVELOPE_MAX_BYTES)).join()
            assertEquals(1, executor.requests.size)
        }
        for (url in listOf("http://torii.example", "http://8.8.8.8:8080")) {
            val refused = StubExecutor(TransportResponse(202, ByteArray(0), "", emptyMap(), null, false))
            client(refused, URI.create(url), allowLocalHttp = true).use { client ->
                assertFailsWith<IllegalArgumentException> { client.submitAnonymousBallot(envelope) }
            }
            assertTrue(refused.requests.isEmpty(), url)
        }
        val local = StubExecutor(TransportResponse(202, ByteArray(0), "", emptyMap(), null, false))
        client(local, URI.create("http://127.0.0.1:8080")).use { client ->
            assertFailsWith<IllegalArgumentException> { client.submitAnonymousBallot(envelope) }
        }
        client(local, URI.create("http://127.0.0.1:8080"), allowLocalHttp = true).use { client ->
            client.submitAnonymousBallot(envelope).join()
        }
        assertEquals(1, local.requests.size)
        assertFailsWith<IllegalArgumentException> {
            client(local, URI.create("https://torii.example/api?x=1"))
        }
        for (invalid in listOf("ftp://torii.example", "https://voter@torii.example", "https://@torii.example", "https:/api")) {
            assertFailsWith<IllegalArgumentException> { client(local, URI.create(invalid)) }
        }
        assertEquals(1, local.requests.size)
    }

    @Test
    fun submissionSucceedsOnlyOnAnEmpty202AndSurfacesStableRefusals() {
        val cases = listOf(
            Triple(400, "anonymous_ballot_malformed", null),
            Triple(400, "anonymous_ballot_proof_rejected", null),
            Triple(413, "anonymous_ballot_oversize", null),
            Triple(415, "anonymous_ballot_unsupported_media_type", null),
            Triple(429, "proof_rate_limited", 1L),
            Triple(503, "anonymous_ballot_ingress_unavailable", 7L),
        )
        for ((status, code, retryAfter) in cases) {
            val headers = LinkedHashMap<String, List<String>>()
            headers["Content-Type"] = listOf("application/json")
            if (retryAfter != null) headers["Retry-After"] = listOf(retryAfter.toString())
            val body = """{"code":"$code","message":"server text that must not be echoed"}"""
            val refusal = assertIs<AnonymousBallotToriiExceptionV1>(
                submitFailure(TransportResponse(status, body.toByteArray(), "", headers, null, false)),
            )
            assertEquals(status, refusal.status)
            assertEquals(code, refusal.code)
            assertEquals(retryAfter, refusal.retryAfterSeconds)
            assertNull(refusal.details)
            assertNull(refusal.rejectCode)
            assertEquals("anonymous ballot submission was refused with HTTP $status ($code)", refusal.message)
            assertIs<ToriiApiException>(refusal)
        }

        // A Norito error envelope (the negotiated format of a Norito client) yields the same code.
        val noritoBody = requireNotNull(javaClass.getResourceAsStream("/torii-error/anonymous-ballot-malformed.nrt"))
            .use { it.readBytes() }
        val noritoRefusal = assertIs<AnonymousBallotToriiExceptionV1>(
            submitFailure(TransportResponse(400, noritoBody, "", emptyMap(), null, false)),
        )
        assertEquals("anonymous_ballot_malformed", noritoRefusal.code)

        // Unparseable, unstable or absent codes and HTTP-date Retry-After values are dropped.
        for ((body, retry) in listOf(
            "<html>proxy</html>" to "Wed, 21 Oct 2026 07:28:00 GMT",
            """{"code":"bad code!","message":"m"}""" to "-1",
            "" to "1, 2",
        )) {
            val refusal = assertIs<AnonymousBallotToriiExceptionV1>(
                submitFailure(TransportResponse(502, body.toByteArray(), "", mapOf("Retry-After" to listOf(retry)), null, false)),
            )
            assertEquals(502, refusal.status)
            assertNull(refusal.code)
            assertNull(refusal.retryAfterSeconds)
            assertEquals("anonymous ballot submission was refused with HTTP 502", refusal.message)
        }

        // 202 is the only success, and it carries no body; redirects are contract violations.
        for (response in listOf(
            TransportResponse(200, ByteArray(0), "", emptyMap(), null, false),
            TransportResponse(204, ByteArray(0), "", emptyMap(), null, false),
            TransportResponse(202, byteArrayOf(1), "", emptyMap(), null, false),
            TransportResponse(202, ByteArray(0), "", emptyMap(), URI.create("https://elsewhere.example/x"), false),
            TransportResponse(202, ByteArray(0), "", emptyMap(), null, true),
        )) {
            val violation = assertIs<ToriiProtocolException>(submitFailure(response))
            assertEquals(ToriiProtocolException.CODE, violation.code)
        }

        // A transport failure keeps its cause and never renders the ballot.
        val failure = submitFailure(null)
        assertEquals("anonymous ballot submission request failed", failure.message)
        assertEquals("connection reset", failure.cause?.message)
    }

    @Test
    fun refusalCodeRequiresIntactBoundedFramingAndUtf8() {
        val json = """{"code":"proof_rate_limited","message":"remote text"}"""
        val body = json.toByteArray()
        val headers = mapOf("Content-Type" to listOf("application/json; charset=utf-8"), "Retry-After" to listOf("3"))
        fun refused(bytes: ByteArray, fields: Map<String, List<String>>) =
            assertIs<AnonymousBallotToriiExceptionV1>(submitFailure(TransportResponse(429, bytes, "", fields, null, false)))
        val limit = json.padEnd(65_536).toByteArray()
        assertEquals("proof_rate_limited", refused(limit, headers).code)
        val damaged = body.copyOf().apply { this[lastIndex - 2] = 0xff.toByte() }
        for ((bytes, fields) in listOf(
            damaged to headers,
            (limit + 32.toByte()) to headers,
            body to headers.minus("Content-Type"),
            body to headers.plus("Content-Type" to listOf("text/plain")),
            body to headers.plus("Content-Encoding" to listOf("gzip")),
            body to headers.plus("Content-Length" to listOf("0")),
            body to headers.plus("Content-Length" to listOf("012")),
            body to headers.plus("Content-Length" to listOf(body.size.toString(), body.size.toString())),
        )) {
            val failure = refused(bytes, fields)
            assertEquals(429, failure.status)
            assertEquals(3L, failure.retryAfterSeconds)
            assertNull(failure.code)
        }
    }

    @Test
    fun injectedExecutorsCannotReturnAmbiguouslyFramedSuccesses() {
        for (headers in listOf(
            mapOf("Content-Length" to listOf("2")),
            mapOf("Content-Length" to listOf("-1")),
            mapOf("Content-Length" to listOf("0", "0")),
            mapOf("Content-Length" to listOf("0"), "Transfer-Encoding" to listOf("chunked")),
            mapOf("Content-Encoding" to listOf("gzip")),
            mapOf("Content-Encoding" to emptyList<String>()),
            mapOf("Content-Encoding" to listOf("identity", "identity")),
        )) {
            val submission = TransportResponse(202, ByteArray(0), "", headers, null, false)
            assertIs<ToriiProtocolException>(submitFailure(submission))
            val read = headers + ("Content-Type" to listOf("application/x-norito"))
            assertIs<ToriiProtocolException>(readFailure(TransportResponse(200, byteArrayOf(1), "", read, null, false)))
        }
    }

    @Test
    fun boardAndAttemptReadsArePublicBoundedNoritoReads() {
        val record = ByteArray(4_096) { (it % 251).toByte() }
        val executor = StubExecutor(noritoResponse(record))
        client(executor).use { client ->
            assertContentEquals(record, client.getAnonymousBallotBoard(scope).join())
            assertContentEquals(record, client.getAnonymousBallotBoard("cd".repeat(64)).join())
            assertContentEquals(record, client.getAnonymousParliamentAttempt(attemptId).join())
            assertContentEquals(record, client.getAnonymousParliamentAttempt("5a".repeat(32)).join())
        }
        assertEquals(4, executor.requests.size)
        val (board, boardHex, attempt, attemptHex) = executor.requests
        val readHeaders = mapOf(
            "Accept" to listOf("application/x-norito"),
            "Accept-Encoding" to listOf("identity"),
        )
        for (request in executor.requests) {
            assertEquals("GET", request.method)
            assertContentEquals(ByteArray(0), request.body)
            assertEquals(readHeaders, request.headers)
            assertEquals(65_536L, request.maximumErrorResponseBytes)
            assertEquals(RequestReplayPolicy.RETRY_SAFE, request.replayPolicy)
            assertFalse(request.headers.keys.any { it.startsWith("X-Iroha-", ignoreCase = true) })
        }
        assertEquals("/api/v1/gov/anonymous-ballots/boards/" + "cd".repeat(64), board.uri.rawPath)
        assertEquals(board.uri, boardHex.uri)
        assertEquals("/api/v1/gov/anonymous-ballots/attempts/" + "5a".repeat(32), attempt.uri.rawPath)
        assertEquals(attempt.uri, attemptHex.uri)
        assertEquals(1_048_576L, board.maximumResponseBytes)
        assertEquals(board.maximumResponseBytes, boardHex.maximumResponseBytes)
        assertEquals(16_777_216L, attempt.maximumResponseBytes)
        assertEquals(attempt.maximumResponseBytes, attemptHex.maximumResponseBytes)

        // Records at their bound are returned; one byte above fails.
        val atBound = StubExecutor(noritoResponse(ByteArray(AnonymousBallotApiV1.BOARD_MAX_BYTES)))
        client(atBound).use { it.getAnonymousBallotBoard(scope).join() }
        assertIs<ToriiProtocolException>(readFailure(noritoResponse(ByteArray(AnonymousBallotApiV1.BOARD_MAX_BYTES + 1))))
        val attemptAbove = StubExecutor(noritoResponse(ByteArray(AnonymousBallotApiV1.ATTEMPT_MAX_BYTES + 1)))
        client(attemptAbove).use { client ->
            val error = assertFailsWith<CompletionException> { client.getAnonymousParliamentAttempt(attemptId).join() }
            assertIs<ToriiProtocolException>(error.cause)
        }
    }

    @Test
    fun readsRejectContractViolationsAndSurfaceAbsence() {
        val notFound = assertIs<AnonymousBallotToriiExceptionV1>(readFailure(TransportResponse(
            404,
            """{"code":"anonymous_ballot_board_not_found","message":"no sealed board"}""".toByteArray(),
            "",
            mapOf("Content-Type" to listOf("application/json")),
            null,
            false,
        )))
        assertEquals(404, notFound.status)
        assertEquals("anonymous_ballot_board_not_found", notFound.code)
        assertEquals("anonymous-ballot board read was refused with HTTP 404 (anonymous_ballot_board_not_found)", notFound.message)

        val norito = mapOf("Content-Type" to listOf("application/x-norito"))
        for (response in listOf(
            TransportResponse(200, byteArrayOf(1), "", mapOf("Content-Type" to listOf("application/json")), null, false),
            TransportResponse(200, byteArrayOf(1), "", mapOf("Content-Type" to listOf("application/x-norito; charset=utf-8")), null, false),
            TransportResponse(200, byteArrayOf(1), "", emptyMap(), null, false),
            TransportResponse(200, ByteArray(0), "", norito, null, false),
            TransportResponse(200, byteArrayOf(1), "", norito + ("Content-Encoding" to listOf("gzip")), null, false),
            TransportResponse(200, byteArrayOf(1), "", norito, null, true),
            TransportResponse(204, byteArrayOf(1), "", norito, null, false),
        )) {
            assertIs<ToriiProtocolException>(readFailure(response))
        }
        val identity = StubExecutor(TransportResponse(
            200, byteArrayOf(9), "", norito + ("Content-Encoding" to listOf("identity")), null, false,
        ))
        client(identity).use { assertContentEquals(byteArrayOf(9), it.getAnonymousBallotBoard(scope).join()) }
        // A response that names the exact request URL as its provenance is accepted.
        val exact = object : HttpTransportExecutor {
            override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> =
                CompletableFuture.completedFuture(TransportResponse(200, byteArrayOf(8), "", norito, request.uri, false))
        }
        client(exact).use { assertContentEquals(byteArrayOf(8), it.getAnonymousBallotBoard(scope).join()) }

        // The local HTTP opt-in is confined to local origins for both public reads.
        val unused = StubExecutor(noritoResponse(byteArrayOf(1)))
        for (allowLocalHttp in listOf(false, true)) {
            client(unused, URI.create("http://torii.example"), allowLocalHttp).use { client ->
                assertFailsWith<IllegalArgumentException> { client.getAnonymousBallotBoard(scope) }
                assertFailsWith<IllegalArgumentException> { client.getAnonymousParliamentAttempt(attemptId) }
            }
        }
        client(unused, URI.create("http://127.0.0.1:8080")).use { client ->
            assertFailsWith<IllegalArgumentException> { client.getAnonymousParliamentAttempt(attemptId) }
        }
        assertTrue(unused.requests.isEmpty())
        client(unused, URI.create("http://127.0.0.1:8080"), allowLocalHttp = true).use { client ->
            client.getAnonymousBallotBoard(scope).join()
            client.getAnonymousParliamentAttempt(attemptId).join()
        }
        assertEquals(2, unused.requests.size)
    }

    @Test
    fun closingTheClientCancelsItsCallsWithoutClosingTheBorrowedExecutor() {
        val pending = CompletableFuture<TransportResponse>()
        val executor = object : HttpTransportExecutor {
            var closed = false
            override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> = pending
            override fun close() { closed = true }
        }
        val client = AnonymousBallotToriiClientV1.builder().executor(executor).baseUri(base).build()
        val call = client.submitAnonymousBallot(envelope)
        client.close()
        assertFailsWith<CompletionException> { call.join() }
        assertFalse(executor.closed)
        assertFailsWith<CompletionException> { client.getAnonymousBallotBoard(scope).join() }
    }

    private fun client(
        executor: HttpTransportExecutor,
        baseUri: URI = base,
        allowLocalHttp: Boolean = false,
    ): AnonymousBallotToriiClientV1 = AnonymousBallotToriiClientV1.builder()
        .executor(executor)
        .baseUri(baseUri)
        .setAllowLocalDevelopmentHttp(allowLocalHttp)
        .build()

    /** The failure of one submission answered with [response] (`null`: a transport failure). */
    private fun submitFailure(response: TransportResponse?): Throwable {
        val executor = StubExecutor(response)
        val error = client(executor).use { client ->
            assertFailsWith<CompletionException> { client.submitAnonymousBallot(envelope).join() }
        }
        val cause = assertNotNull(error.cause)
        val rendered = cause.toString() + cause.message
        assertFalse(rendered.contains("server text"), rendered)
        assertFalse(rendered.contains(AnonymousBallotApiV1.lowerHex(envelope.copyOf(16))), rendered)
        return cause
    }

    private fun readFailure(response: TransportResponse): Throwable {
        val error = client(StubExecutor(response)).use { client ->
            assertFailsWith<CompletionException> { client.getAnonymousBallotBoard(scope).join() }
        }
        return assertNotNull(error.cause)
    }

    private fun noritoResponse(body: ByteArray): TransportResponse =
        TransportResponse(
            200,
            body,
            "OK",
            mapOf("Content-Type" to listOf("application/x-norito"), "Cache-Control" to listOf("no-store")),
            null,
            false,
        )

    private class StubExecutor(var next: TransportResponse?) : HttpTransportExecutor {
        val requests = mutableListOf<TransportRequest>()

        override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
            requests.add(request)
            val response = next
                ?: return CompletableFuture<TransportResponse>().apply {
                    completeExceptionally(java.io.IOException("connection reset"))
                }
            return CompletableFuture.completedFuture(response)
        }
    }

    private class RecordingObserver : ClientObserver {
        var calls = 0
        override fun onRequest(request: TransportRequest) { calls += 1 }
        override fun onResponse(request: TransportRequest, response: ClientResponse) { calls += 1 }
        override fun onFailure(request: TransportRequest, error: Throwable) { calls += 1 }
    }
}
