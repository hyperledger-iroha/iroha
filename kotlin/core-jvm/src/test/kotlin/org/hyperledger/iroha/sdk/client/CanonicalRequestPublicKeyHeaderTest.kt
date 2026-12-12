package org.hyperledger.iroha.sdk.client

import java.io.File
import java.math.BigInteger
import java.net.URI
import java.nio.charset.StandardCharsets
import java.security.KeyPairGenerator
import java.security.Signature
import java.util.Base64
import java.util.concurrent.CompletableFuture
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.transport.TransportRequest
import org.hyperledger.iroha.sdk.client.transport.TransportResponse
import org.hyperledger.iroha.sdk.testing.TestNetworkIds

/**
 * `X-Iroha-Public-Key` on canonical requests (`specs/account_id_commitment.md` section 6.3),
 * checked against the vectors of Rust's `canonical_request_public_key_header_value` test.
 */
class CanonicalRequestPublicKeyHeaderTest {
    private val networkId = TestNetworkIds.canonical()
    private val account = "alice@universal"
    private val uri = URI.create("https://example.com/v1/test?b=2&a=1")
    private val body = "{\"x\":1}".toByteArray(StandardCharsets.UTF_8)
    private val signedHeaders = listOf(
        CanonicalRequestSigner.HEADER_ACCOUNT,
        CanonicalRequestSigner.HEADER_SIGNATURE,
        CanonicalRequestSigner.HEADER_TIMESTAMP_MS,
        CanonicalRequestSigner.HEADER_NONCE,
    )

    @Test
    fun headerValueIsStrictPaddedBase64OfTheUntaggedKey() {
        assertEquals("X-Iroha-Public-Key", CanonicalRequestSigner.HEADER_PUBLIC_KEY)
        assertEquals(
            "zn+kbJ3OfqSxJeLja9tj6jMHPnWQrJKBauHoYbcEiwM=",
            CanonicalRequestSigner.publicKeyHeaderValue(
                hex("CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"),
            ),
        )
        assertEquals(RFC8032_PUBLIC_KEY_HEADER, CanonicalRequestSigner.publicKeyHeaderValue(RFC8032_PUBLIC_KEY))
        // ML-DSA-65 keys (1,952 bytes) need 2,604 characters and ML-DSA-87 keys 3,456.
        for ((caseId, length) in listOf("V3" to 2_604, "V4" to 3_456)) {
            val key = fixtureKey(caseId)
            val header = CanonicalRequestSigner.publicKeyHeaderValue(key)
            assertEquals(length, header.length, caseId)
            assertContentEquals(key, Base64.getDecoder().decode(header), caseId)
        }
    }

    @Test
    fun headerValueIsBoundedAt8258KeyBytes() {
        assertEquals(8_258, CanonicalRequestSigner.CANONICAL_REQUEST_MAX_PUBLIC_KEY_BYTES_V1)
        val longest = CanonicalRequestSigner.publicKeyHeaderValue(ByteArray(8_258) { 0xA7.toByte() })
        assertEquals(11_012, longest.length)
        assertFalse(longest.contains('\n') || longest.contains('\r'))
        for (size in listOf(0, 8_259)) {
            assertFailsWith<IllegalArgumentException> { CanonicalRequestSigner.publicKeyHeaderValue(ByteArray(size)) }
        }
    }

    @Test
    fun authCarriesAnOptionalDefensivelyCopiedKey() {
        val signer = RequestSigner { ByteArray(64) { 1 } }
        assertNull(ToriiCanonicalRequestAuth(account, signer).publicKey())
        assertNull(ToriiCanonicalRequestAuth(account, signer, 1L, "fixed").publicKey())
        val source = RFC8032_PUBLIC_KEY.copyOf()
        val auth = ToriiCanonicalRequestAuth(account, signer, source)
        source[0] = (source[0].toInt() xor 0xFF).toByte()
        val returned = requireNotNull(auth.publicKey())
        assertContentEquals(RFC8032_PUBLIC_KEY, returned)
        returned[0] = 0
        assertContentEquals(RFC8032_PUBLIC_KEY, auth.publicKey())
        for (invalid in listOf(ByteArray(0), ByteArray(8_259))) {
            assertFailsWith<IllegalArgumentException> { ToriiCanonicalRequestAuth(account, signer, invalid) }
        }
    }

    @Test
    fun headersNameTheKeyOutsideTheSignedMessage() {
        val keyPair = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        val rawPublicKey = keyPair.public.encoded.takeLast(32).toByteArray()
        val signed = ArrayList<ByteArray>()
        val signer = RequestSigner { message ->
            signed.add(message.copyOf())
            RequestSigner.ed25519(keyPair.private).sign(message)
        }
        fun headers(publicKey: ByteArray?) = CanonicalRequestSigner.buildHeaders(
            networkId, "POST", uri, body, account, signer, 1_700_000_000_000L, "kotlin-public-key-header", publicKey,
        )
        val withoutKey = headers(null)
        val withKey = headers(rawPublicKey)
        assertEquals(signedHeaders, withoutKey.keys.toList())
        assertEquals(signedHeaders + CanonicalRequestSigner.HEADER_PUBLIC_KEY, withKey.keys.toList())
        assertEquals(Base64.getEncoder().encodeToString(rawPublicKey), withKey[CanonicalRequestSigner.HEADER_PUBLIC_KEY])
        assertEquals(
            withoutKey,
            CanonicalRequestSigner.buildHeaders(
                networkId, "POST", uri, body, account, signer, 1_700_000_000_000L, "kotlin-public-key-header",
            ),
        )
        assertEquals(3, signed.size)
        val message = CanonicalRequestSigner.canonicalRequestSignatureMessage(
            networkId, "POST", uri, body, 1_700_000_000_000L, "kotlin-public-key-header",
        )
        signed.forEach { assertContentEquals(message, it) }
        assertFalse(contains(message, rawPublicKey))
        val verifier = Signature.getInstance("Ed25519")
        verifier.initVerify(keyPair.public)
        verifier.update(message)
        assertTrue(verifier.verify(Base64.getDecoder().decode(withKey[CanonicalRequestSigner.HEADER_SIGNATURE])))
        // An invalid key is refused before anything is signed.
        assertFailsWith<IllegalArgumentException> { headers(ByteArray(0)) }
        assertEquals(3, signed.size)
    }

    @Test
    fun authSendsItsKeyOnEveryRequest() {
        val signer = RequestSigner { ByteArray(64) { 2 } }
        val perRequest = ToriiCanonicalRequestAuth(account, signer, RFC8032_PUBLIC_KEY)
        repeat(2) {
            val headers = perRequest.headers(networkId, "GET", uri, null)
            assertEquals(RFC8032_PUBLIC_KEY_HEADER, headers[CanonicalRequestSigner.HEADER_PUBLIC_KEY])
        }
        val explicit = ToriiCanonicalRequestAuth(account, signer, 5L, "explicit", RFC8032_PUBLIC_KEY)
        assertEquals(
            RFC8032_PUBLIC_KEY_HEADER,
            explicit.headers(networkId, "GET", uri, null)[CanonicalRequestSigner.HEADER_PUBLIC_KEY],
        )
        val withoutKey = ToriiCanonicalRequestAuth(account, signer).headers(networkId, "GET", uri, null)
        assertEquals(signedHeaders, withoutKey.keys.toList())
    }

    @Test
    fun aDaProofRequestSendsTheKeyAndRefusesAPrecomputedOne() {
        val executor = CapturingExecutor()
        val auth = ToriiCanonicalRequestAuth(account, RequestSigner { ByteArray(64) { 3 } }, RFC8032_PUBLIC_KEY)
        fun client(defaultHeaders: Map<String, String>) = DaToriiClient.builder()
            .executor(executor)
            .authenticatedProofs(LocalSigningContext(networkId), auth)
            .baseUri(URI.create("https://example.com"))
            .defaultHeaders(defaultHeaders)
            .build()
        fun prove(client: DaToriiClient) = client.proveCommitment(
            DaModels.CommitmentProofRequest(
                manifestHash = DaModels.Digest32.fromHex("11".repeat(32)),
                laneId = 7,
                epoch = BigInteger.ONE,
                sequence = BigInteger.ONE,
            ),
        )
        assertNull(prove(client(emptyMap())).join())
        val sent = requireNotNull(executor.lastRequest)
        assertEquals(listOf(RFC8032_PUBLIC_KEY_HEADER), sent.headers[CanonicalRequestSigner.HEADER_PUBLIC_KEY])
        val sentCount = executor.count
        for (name in listOf(CanonicalRequestSigner.HEADER_ACCOUNT, CanonicalRequestSigner.HEADER_PUBLIC_KEY)) {
            assertFailsWith<IllegalArgumentException>(name) {
                prove(client(mapOf(name to RFC8032_PUBLIC_KEY_HEADER)))
            }
        }
        assertEquals(sentCount, executor.count)
    }

    @Test
    fun theKeyHeaderIsClassedWithTheAccountHeader() {
        for (name in listOf(CanonicalRequestSigner.HEADER_ACCOUNT, CanonicalRequestSigner.HEADER_PUBLIC_KEY)) {
            assertTrue(TransportSecurity.headersContainCredentials(mapOf(name to "value")), name)
            assertFailsWith<IllegalArgumentException>(name) {
                OperatorRequestSigner.requireGeneratedAuth(mapOf(name to "value"))
            }
        }
    }

    private class CapturingExecutor : HttpTransportExecutor {
        var lastRequest: TransportRequest? = null
        var count = 0

        override fun execute(request: TransportRequest): CompletableFuture<TransportResponse> {
            lastRequest = request
            count += 1
            return CompletableFuture.completedFuture(
                TransportResponse.builder()
                    .setStatusCode(200)
                    .addHeader("Content-Type", "application/json; charset=utf-8")
                    .setBody("null".toByteArray(StandardCharsets.UTF_8))
                    .build(),
            )
        }
    }

    private companion object {
        // RFC 8032 section 7.1, TEST 1.
        val RFC8032_PUBLIC_KEY = hex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
        const val RFC8032_PUBLIC_KEY_HEADER = "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="

        fun hex(text: String): ByteArray = ByteArray(text.length / 2) { index ->
            text.substring(index * 2, index * 2 + 2).toInt(16).toByte()
        }

        fun contains(haystack: ByteArray, needle: ByteArray): Boolean =
            (0..haystack.size - needle.size).any { start ->
                needle.indices.all { haystack[start + it] == needle[it] }
            }

        fun fixtureKey(caseId: String): ByteArray {
            val file = generateSequence(File(".").canonicalFile) { it.parentFile }
                .map { File(it, "fixtures/account/id_commitment_vectors.json") }
                .first(File::isFile)
            val fixture = JsonParser.parse(file.readText(Charsets.UTF_8)) as Map<*, *>
            val vector = (fixture["positive"] as List<*>).map { it as Map<*, *> }.first { it["case_id"] == caseId }
            return hex((vector["controller"] as Map<*, *>)["public_key_hex"] as String)
        }
    }
}
