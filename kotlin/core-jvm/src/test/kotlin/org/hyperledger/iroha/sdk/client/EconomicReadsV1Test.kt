// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.client

import java.io.File
import java.net.URI
import java.security.KeyPairGenerator
import java.security.Signature
import java.util.Base64
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CompletionException
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.client.transport.RequestReplayPolicy
import org.hyperledger.iroha.sdk.client.transport.TransportRequest
import org.hyperledger.iroha.sdk.client.transport.TransportResponse
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys

/** Signed economic reads against frames produced by the Rust encoder. */
class EconomicReadsV1Test {
    private class Row(val name: String, val identity: String?, val path: String?, val frame: ByteArray)

    private val fixture = generateSequence(File("").canonicalFile) { it.parentFile }
        .map { it.resolve("fixtures/governance/economic_reads_v1.json") }
        .first { it.isFile }
        .let { JsonParser.parse(it.readText()) as Map<*, *> }
    private val network = NetworkId.parse(text("network_id"))
    private val id = text("id")
    private val case = text("case_id")
    private val reads = rows("reads")
    private val foreign = rows("foreign")
    private val keys = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()

    private fun text(name: String) = fixture[name] as String

    private fun rows(name: String) = (fixture[name] as List<*>).map { value ->
        val row = value as Map<*, *>
        Row(
            row["name"] as String, row["identity"] as String?, row["path"] as String?,
            (row["frame_hex"] as String).chunked(2).map { it.toInt(16).toByte() }.toByteArray(),
        )
    }

    private fun frame(name: String) = reads.single { it.name == name }.frame

    private fun auth(account: String = text("account_id")) = ToriiCanonicalRequestAuth(
        account, RequestSigner.ed25519(keys.private), TestEd25519Keys.rawPublicKey(keys.public),
    )

    private class Executor(
        private val status: Int,
        private val body: ByteArray,
        private val headers: Map<String, List<String>>,
        private val finalUri: URI?,
    ) : HttpTransportExecutor {
        val requests = mutableListOf<TransportRequest>()

        override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
            requests += request
            return CompletableFuture.completedFuture(
                TransportResponse.builder().setStatusCode(status).setBody(body).setHeaders(headers)
                    .setNetworkProvenance(finalUri ?: request.uri, false).build(),
            )
        }
    }

    private fun executor(
        body: ByteArray,
        status: Int = 200,
        headers: Map<String, List<String>> = mapOf("Content-Type" to listOf(NORITO)),
        finalUri: URI? = null,
    ) = Executor(status, body, headers, finalUri)

    private fun transport(executor: Executor) = HttpClientTransport(
        executor,
        ClientConfig.builder().setBaseUri(URI.create("https://torii.example"))
            .setLocalSigningContext(LocalSigningContext(network)).build(),
    )

    private fun read(
        name: String,
        executor: Executor,
        id: String = this.id,
        case: String = this.case,
        auth: ToriiCanonicalRequestAuth = auth(),
    ): ByteArray {
        val client = transport(executor)
        val result = when (name) {
            "facility" -> client.getEconomicFacilityWireV1(id, auth)
            "mandate" -> client.getEconomicMandateWireV1(id, auth)
            "order" -> client.getEconomicOrderWireV1(id, auth)
            "receipt" -> client.getEconomicReceiptWireV1(id, auth)
            "petition" -> client.getEconomicPetitionWireV1(id, case, auth)
            "participation" -> client.getEconomicParticipationWireV1(id, auth)
            "own_participation" -> client.getOwnEconomicParticipationWireV1(id, auth)
            else -> error("unknown read $name")
        }
        return try {
            result.join()
        } catch (failure: CompletionException) {
            throw requireNotNull(failure.cause)
        }
    }

    private fun assertRefused(
        name: String,
        executor: Executor,
        expected: String,
        id: String = this.id,
        case: String = this.case,
        auth: ToriiCanonicalRequestAuth = auth(),
    ) {
        val failure = assertFailsWith<IllegalArgumentException> { read(name, executor, id, case, auth) }
        assertTrue(expected in failure.message.orEmpty(), "$name: ${failure.message}")
    }

    @Test
    fun everyReadSignsItsExactPathAndReturnsTheOriginalFrame() {
        assertEquals(7, reads.size)
        for (row in reads) {
            val executor = executor(row.frame)
            assertContentEquals(row.frame, read(row.name, executor))
            val request = executor.requests.single()
            assertEquals("GET", request.method)
            assertEquals("https://torii.example${row.path}", request.uri.toASCIIString())
            assertEquals(RequestReplayPolicy.ONE_SHOT, request.replayPolicy)
            assertEquals(32L * 1024L, request.maximumResponseBytes)
            fun header(name: String) = request.headers.entries.single { it.key.equals(name, true) }.value.single()
            assertEquals(NORITO, header("Accept"))
            assertEquals("identity", header("Accept-Encoding"))
            assertEquals("no-store", header("Cache-Control"))
            assertEquals(
                AccountAddress.fromI105(text("account_id"), null).canonicalHex(),
                header(CanonicalRequestSigner.HEADER_ACCOUNT),
            )
            val verifier = Signature.getInstance("Ed25519")
            verifier.initVerify(keys.public)
            verifier.update(
                CanonicalRequestSigner.canonicalRequestSignatureMessage(
                    network, "GET", request.uri, null,
                    header(CanonicalRequestSigner.HEADER_TIMESTAMP_MS).toLong(),
                    header(CanonicalRequestSigner.HEADER_NONCE),
                ),
            )
            assertTrue(verifier.verify(Base64.getDecoder().decode(header(CanonicalRequestSigner.HEADER_SIGNATURE))))
        }
    }

    @Test
    fun aFrameForAnotherNetworkRecordCaseOrAccountIsRefused() {
        assertEquals(17, foreign.size)
        assertEquals(
            setOf("facility", "own_participation"),
            foreign.filter { it.identity == "account" }.map { it.name }.toSet(),
        )
        assertEquals(setOf("network", "subject", "case", "account"), foreign.map { it.identity }.toSet())
        for (row in foreign) {
            val expected = if (row.identity == "network") "another network" else "another record"
            assertRefused(row.name, executor(row.frame), expected)
        }
    }

    @Test
    fun everyOtherRecordTypeIsRefused() {
        for (expected in reads) {
            for (other in reads) {
                if (other.name != expected.name) assertRefused(expected.name, executor(other.frame), "Schema mismatch")
            }
        }
    }

    @Test
    fun damagedFramesAreRefused() {
        val order = frame("order")
        val header = NoritoHeader.HEADER_LENGTH
        val flipped = order.copyOf().also { it[it.size - 1] = (it[it.size - 1].toInt() xor 1).toByte() }
        assertRefused("order", executor(flipped), "Checksum mismatch")
        assertRefused("order", executor(order + 0.toByte()), "Norito")
        assertRefused("order", executor(order.copyOf(order.size - 1)), "Length mismatch")
        assertRefused("order", executor(order.copyOf(20)), "Insufficient data")
        val padded = order.copyOf(header) + ByteArray(8) + order.copyOfRange(header, order.size)
        assertRefused("order", executor(padded), "canonical frame")
        val facility = frame("facility")
        val unpadded = facility.copyOf(header) + facility.copyOfRange(header + 8, facility.size)
        assertRefused("facility", executor(unpadded), "canonical frame")
        val otherLayout = order.copyOf().also { it[header - 1] = 0 }
        assertRefused("order", executor(otherLayout), "canonical frame")
    }

    @Test
    fun identifiersAndTheOwnAccountAreExact() {
        for (row in reads) {
            for (bad in listOf(id.uppercase(), "0x$id", "$id ", id.drop(2), "$id/me", "", "\u0660".repeat(64))) {
                val executor = executor(row.frame)
                assertRefused(row.name, executor, "64 lowercase hexadecimal", id = bad)
                assertTrue(executor.requests.isEmpty())
            }
        }
        val petition = executor(frame("petition"))
        assertRefused("petition", petition, "caseId must be exactly 64 lowercase", case = case.uppercase())
        assertTrue(petition.requests.isEmpty())
        // A server cannot name the account behind an alias to this client.
        for (name in listOf("facility", "own_participation")) {
            val own = executor(frame(name))
            assertRefused(name, own, "canonical I105", auth = auth("alice@universal"))
            assertTrue(own.requests.isEmpty())
        }
    }

    @Test
    fun transformedRedirectedAndOversizedResponsesAreRefused() {
        val order = frame("order")
        fun headers(vararg extra: Pair<String, String>) =
            mapOf("Content-Type" to listOf(NORITO)) + extra.associate { it.first to listOf(it.second) }
        assertRefused("order", executor(order, headers = headers("Content-Type" to "$NORITO; v=1")), "Content-Type")
        assertRefused("order", executor(order, headers = emptyMap()), "Content-Type")
        assertRefused("order", executor(order, headers = headers("Content-Encoding" to "gzip")), "Content-Encoding")
        assertRefused("order", executor(order, headers = headers("Content-Length" to "3")), "Content-Length")
        assertRefused("order", executor(ByteArray(0)), "empty")
        assertRefused("order", executor(ByteArray(32 * 1024 + 1)), "exceeds")
        val elsewhere = URI.create("https://other.example/v1/gov/economics/orders/$id")
        assertRefused("order", executor(order, finalUri = elsewhere), "exact signed URL")
        assertContentEquals(order, read("order", executor(order, headers = headers("Content-Encoding" to "identity"))))
    }

    @Test
    fun aRefusalKeepsItsStatusAndIsSentOnce() {
        for (status in listOf(307, 403, 404, 503)) {
            val body = """{"code":"refused","message":"signer cannot read this record"}""".toByteArray()
            val executor = executor(body, status, mapOf("Content-Type" to listOf("application/json")))
            val failure = assertFailsWith<ToriiApiException> { read("receipt", executor) }
            assertEquals(status, failure.status)
            assertEquals(1, executor.requests.size)
            assertTrue(executor.requests.single().body.isEmpty())
        }
    }

    private companion object {
        const val NORITO = "application/x-norito"
    }
}
