package org.hyperledger.iroha.sdk.client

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
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.client.transport.TransportRequest
import org.hyperledger.iroha.sdk.client.transport.TransportResponse
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils
import org.hyperledger.iroha.sdk.kaigi.KaigiCallViewV1
import org.hyperledger.iroha.sdk.kaigi.KaigiParticipationV1
import org.hyperledger.iroha.sdk.kaigi.KaigiProofErrorCodeV1
import org.hyperledger.iroha.sdk.kaigi.KaigiProofExceptionV1
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.testing.TestNetworkIds

/** The two reads of a Kaigi call: the public view and an account's own standing. */
class HttpClientTransportKaigiTest {
    private val network = TestNetworkIds.canonical()
    private val keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
    private val publicKey = TestEd25519Keys.rawPublicKey(keyPair.public)
    private val member = AccountAddress.fromAccount(publicKey, "ed25519").toI105Default()
    private val host = AccountAddress.fromAccount(TestEd25519Keys.publicKey(7), "ed25519").toI105Default()
    private val callId = KaigiInstructionUtils.CallId("wonderland.universal", "朝会:team/1")

    @Test
    fun `the read is one signed GET of one path segment`() {
        val executor = Executor(200, baseline())
        val participation = executor.read()

        val request = executor.requests.single()
        assertEquals("GET", request.method)
        assertEquals(
            "https://torii.example/v1/kaigi/calls/" +
                "wonderland.universal%3A%E6%9C%9D%E4%BC%9A%3Ateam%2F1/participation",
            request.uri.toString(),
        )
        assertTrue(request.body.isEmpty())
        assertEquals(65_536L, request.maximumResponseBytes)
        assertEquals(
            listOf(AccountAddress.parseEncoded(member, null).canonicalHex()),
            request.headers[CanonicalRequestSigner.HEADER_ACCOUNT],
        )
        assertEquals(listOf("$TIMESTAMP_MS"), request.headers[CanonicalRequestSigner.HEADER_TIMESTAMP_MS])
        assertEquals(listOf(NONCE), request.headers[CanonicalRequestSigner.HEADER_NONCE])
        val signature = request.headers.getValue(CanonicalRequestSigner.HEADER_SIGNATURE).single()
        val verifier = Signature.getInstance("Ed25519")
        verifier.initVerify(keyPair.public)
        verifier.update(
            CanonicalRequestSigner.canonicalRequestSignatureMessage(
                network, "GET", request.uri, null, TIMESTAMP_MS, NONCE,
            ),
        )
        assertTrue(verifier.verify(Base64.getDecoder().decode(signature)))
        assertEquals(callId, participation.callId)
    }

    @Test
    fun `the call view is one unsigned GET of the requested call`() {
        val fields = arrayOf<Pair<String, String?>>(
            "call_id" to "\"${callId.domainId}:${callId.callName}\"", "status" to "\"active\"",
            "metadata" to "{\"weight\":0.5}", "roster_root_hex" to "\"${"01".repeat(32)}\"",
            "instance_hex" to "\"${"ab".repeat(32)}\"",
        )
        fun view(vararg changes: Pair<String, String?>) = Executor(200, body(linkedMapOf(*fields), changes))
        val executor = view()
        val call = executor.readCall()
        assertEquals(callId, call.callId)
        assertEquals("active", call.status)
        assertNull(call.tariff)
        assertContentEquals(ByteArray(32) { 0xAB.toByte() }, call.callInstance().instance())
        val request = executor.requests.single()
        assertEquals("GET", request.method)
        assertEquals(
            "https://torii.example/v1/kaigi/calls/wonderland.universal%3A%E6%9C%9D%E4%BC%9A%3Ateam%2F1",
            request.uri.toString(),
        )
        assertTrue(request.body.isEmpty())
        assertEquals(2_097_152L, request.maximumResponseBytes)
        assertTrue(request.headers.keys.none { it.startsWith("X-Iroha-", ignoreCase = true) })

        for (change in listOf(
            "call_id" to "\"wonderland.universal:other\"", "status" to "\"paused\"", "status" to null,
            "tariff" to "null", "instance_hex" to "null",
        )) {
            val error = assertFailsWith<CompletionException>("$change") { view(change).readCall() }
            assertEquals(
                KaigiProofErrorCodeV1.INVALID_STATEMENT, assertIs<KaigiProofExceptionV1>(error.cause).code, "$change",
            )
        }
        val missing = assertFailsWith<CompletionException> { Executor(404, "{}").readCall() }
        assertEquals(404, assertIs<ToriiApiException>(missing.cause).status)
    }

    @Test
    fun `a baseline private call yields its proof state`() {
        val joined = Executor(200, baseline()).read()
        assertRefused { joined.callInstance() }
        assertEquals(member, joined.originalAccountId)
        assertEquals("active", joined.status)
        assertTrue(joined.isActive)
        assertFalse(joined.isHost)
        assertFalse(joined.admissionGranted)
        val state = joined.callState()
        assertEquals(network, state.networkId)
        assertEquals(callId, state.callId)
        assertEquals(host, state.hostId)
        assertEquals(member, state.subjectId)
        assertEquals(3L, state.participationSequence)
        assertEquals(2, state.segmentIndex)
        assertContentEquals(ByteArray(32) { 0xAB.toByte() }, state.authorizationRoot())
        assertContentEquals(ByteArray(32).also { it[0] = 5 }, state.activeCommitment!!.toLeBytes())

        val invited = Executor(
            200,
            baseline(
                "active" to "false", "admission_granted" to "true", "sequence" to "1",
                "host_account_id" to null, "active_commitment_hex" to null,
            ),
        ).read()
        assertTrue(invited.admissionGranted)
        assertNull(invited.callState(host).activeCommitment)
        assertRefused { invited.callState() }
    }

    @Test
    fun `a typed call yields its instance`() {
        for (privacy in listOf("transparent", "private")) {
            val call = Executor(200, typed("privacy_mode" to "\"$privacy\"")).read().callInstance()
            assertEquals(network, call.networkId)
            assertEquals(callId, call.callId)
            assertContentEquals(ByteArray(32) { 0xAB.toByte() }, call.instance())
        }
        assertNull(Executor(200, typed()).read().deposit)
        val ended = Executor(200, typed("status" to "\"ended\"", "active" to "false")).read()
        assertEquals("ended", ended.status)
        assertRefused { ended.callState(host) }
    }

    @Test
    fun `an answer for another call or account is refused`() {
        val changes = listOf(
            "call_id" to "\"wonderland.universal:other\"",
            "original_account_id" to "\"$host\"",
            "original_account_id" to "\"alice@universal\"",
            "original_account_id" to null,
            "status" to "\"paused\"",
            "is_host" to "\"false\"",
        )
        for (change in changes) {
            val error = assertFailsWith<CompletionException>("$change") { Executor(200, baseline(change)).read() }
            assertEquals(
                KaigiProofErrorCodeV1.INVALID_STATEMENT, assertIs<KaigiProofExceptionV1>(error.cause).code, "$change",
            )
        }
    }

    @Test
    fun `the refusal names the account that the answer named`() {
        val answer = baseline("original_account_id" to "\"$host\"")
        val error = assertFailsWith<CompletionException> { Executor(200, answer).read() }
        val refused = assertIs<KaigiProofExceptionV1>(error.cause)
        assertEquals(KaigiProofErrorCodeV1.INVALID_STATEMENT, refused.code)
        assertEquals(host, refused.namedAccountId)
        assertEquals(
            "the call knows this member as $host; pass it as the original account if it is a former ID of yours",
            refused.message,
        )

        val foreignCall = baseline("call_id" to "\"wonderland.universal:other\"", "original_account_id" to "\"$host\"")
        val other = assertFailsWith<CompletionException> { Executor(200, foreignCall).read() }
        assertNull(assertIs<KaigiProofExceptionV1>(other.cause).namedAccountId)
    }

    @Test
    fun `a rekeyed account names the identity it was created with`() {
        val rekeyed = baseline("original_account_id" to "\"$host\"", "is_host" to "true", "sequence" to "0")
        val participation = Executor(200, rekeyed).read(originalAccountId = host)
        assertEquals(host, participation.originalAccountId)
        assertTrue(participation.callState().isHost)

        val executor = Executor(200, rekeyed)
        assertFailsWith<IllegalArgumentException> { executor.read(originalAccountId = "alice@universal") }
        assertTrue(executor.requests.isEmpty())
    }

    @Test
    fun `a missing call a refused signature and an oversized answer differ`() {
        for (status in listOf(401, 403, 404)) {
            val error = assertFailsWith<CompletionException> { Executor(status, "{}").read() }
            assertEquals(status, assertIs<ToriiApiException>(error.cause).status)
        }
        val oversized = baseline() + " ".repeat(65_536)
        val error = assertFailsWith<CompletionException> { Executor(200, oversized).read() }
        assertIs<IllegalArgumentException>(error.cause)
    }

    private fun assertRefused(action: () -> Unit) {
        assertEquals(
            KaigiProofErrorCodeV1.INVALID_STATEMENT, assertFailsWith<KaigiProofExceptionV1> { action() }.code,
        )
    }

    private fun baseline(vararg changes: Pair<String, String?>): String = body(
        linkedMapOf(
            "call_id" to "\"${callId.domainId}:${callId.callName}\"",
            "privacy_mode" to "\"private\"",
            "status" to "\"active\"",
            "expires_at_ms" to "1700000600000",
            "is_host" to "false",
            "active" to "true",
            "admission_granted" to "false",
            "original_account_id" to "\"$member\"",
            "host_account_id" to "\"$host\"",
            "sequence" to "3",
            "active_commitment_hex" to "\"05${"00".repeat(31)}\"",
            "roster_root_hex" to "\"${"ab".repeat(32)}\"",
            "segments_recorded" to "2",
        ),
        changes,
    )

    private fun typed(vararg changes: Pair<String, String?>): String = body(
        linkedMapOf(
            "call_id" to "\"${callId.domainId}:${callId.callName}\"",
            "privacy_mode" to "\"transparent\"",
            "status" to "\"active\"",
            "expires_at_ms" to "1700000600000",
            "is_host" to "false",
            "active" to "true",
            "admission_granted" to "false",
            "original_account_id" to "\"$member\"",
            "host_account_id" to "\"$host\"",
            "roster_root_hex" to "\"${"ab".repeat(32)}\"",
            "instance_hex" to "\"${"ab".repeat(32)}\"",
            "segments_recorded" to "0",
        ),
        changes,
    )

    private fun body(fields: LinkedHashMap<String, String?>, changes: Array<out Pair<String, String?>>): String {
        fields.putAll(changes)
        return fields.filterValues { it != null }.map { "\"${it.key}\":${it.value}" }.joinToString(",", "{", "}")
    }

    private inner class Executor(private val status: Int, private val body: String) : HttpTransportExecutor {
        val requests = mutableListOf<TransportRequest>()

        override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
            requests.add(request)
            return CompletableFuture.completedFuture(
                TransportResponse.builder()
                    .setStatusCode(status)
                    .addHeader("Content-Type", "application/json")
                    .setBody(body.toByteArray(Charsets.UTF_8))
                    .build(),
            )
        }

        private fun torii() = HttpClientTransport(
            this,
            ClientConfig.builder()
                .setBaseUri(URI.create("https://torii.example"))
                .setLocalSigningContext(LocalSigningContext(network))
                .build(),
        )

        fun readCall(): KaigiCallViewV1 = torii().getKaigiCall(callId).join()

        fun read(originalAccountId: String = member): KaigiParticipationV1 {
            val auth = ToriiCanonicalRequestAuth(
                member, RequestSigner.ed25519(keyPair.private), TIMESTAMP_MS, NONCE, publicKey,
            )
            return torii().getKaigiCallParticipation(callId, auth, originalAccountId).join()
        }
    }

    private companion object {
        const val TIMESTAMP_MS = 1_700_000_000_001L
        const val NONCE = "kaigi-nonce-1"
    }
}
