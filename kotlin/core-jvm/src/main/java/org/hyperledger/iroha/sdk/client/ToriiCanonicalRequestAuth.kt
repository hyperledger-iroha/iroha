package org.hyperledger.iroha.sdk.client

import java.net.URI
import java.util.concurrent.atomic.AtomicBoolean
import org.hyperledger.iroha.sdk.core.model.NetworkId

/**
 * Account identity and application-owned signer for authenticated Torii endpoints.
 *
 * [signer] only signs; it may be a remote or hardware signer that cannot name its key. The
 * optional public key is the signer's canonical public-key bytes without an algorithm tag; when it
 * is set, every request also sends it in [CanonicalRequestSigner.HEADER_PUBLIC_KEY]. It is never
 * read from [accountId], and the signed message does not contain it.
 *
 * With the two-argument constructor every signed request gets a fresh timestamp and random nonce,
 * so one instance can sign any number of requests. Passing an explicit [timestampMs] and [nonce]
 * (for deterministic tests or externally reserved nonces) makes the instance single-use: Torii
 * rejects a replayed nonce, so a second signing attempt fails locally with
 * [IllegalStateException] instead of sending a request that cannot succeed.
 */
class ToriiCanonicalRequestAuth(
    @JvmField val accountId: String,
    @JvmField val signer: RequestSigner,
    @JvmField val timestampMs: Long?,
    @JvmField val nonce: String?,
    publicKey: ByteArray?,
) {
    // TODO(account-id cutover): required for single-key requests once Torii requires
    // X-Iroha-Public-Key (specs/account_id_commitment.md section 6.3).
    private val publicKeyBytes: ByteArray? = publicKey?.copyOf()
    private val explicitFreshnessUsed = AtomicBoolean(false)

    init {
        require((timestampMs == null) == (nonce == null)) { "timestampMs and nonce must be provided together" }
        require(timestampMs == null || timestampMs >= 0) { "timestampMs must be non-negative" }
        publicKeyBytes?.let { CanonicalRequestSigner.requirePublicKeyLength(it) }
    }

    constructor(
        accountId: String,
        signer: RequestSigner,
        timestampMs: Long?,
        nonce: String?,
    ) : this(accountId, signer, timestampMs, nonce, null)

    constructor(accountId: String, signer: RequestSigner) : this(accountId, signer, null, null, null)

    constructor(
        accountId: String,
        signer: RequestSigner,
        publicKey: ByteArray?,
    ) : this(accountId, signer, null, null, publicKey)

    /** A copy of the signer's canonical public-key bytes, or null when requests do not name the key. */
    fun publicKey(): ByteArray? = publicKeyBytes?.copyOf()

    /** Whether this instance carries a caller-chosen timestamp and nonce (single-use). */
    val hasExplicitFreshness: Boolean get() = nonce != null

    /**
     * The canonical headers for one request to [uri]: four, plus
     * [CanonicalRequestSigner.HEADER_PUBLIC_KEY] when the public key is set.
     *
     * @throws IllegalStateException when an explicit nonce was already used
     */
    internal fun headers(networkId: NetworkId, method: String, uri: URI, body: ByteArray?): Map<String, String> {
        val explicitNonce = nonce
            ?: return CanonicalRequestSigner.buildHeaders(networkId, method, uri, body, accountId, signer, publicKeyBytes)
        check(explicitFreshnessUsed.compareAndSet(false, true)) {
            "this ToriiCanonicalRequestAuth carries an explicit nonce that was already used; " +
                "create a new instance, or omit timestampMs/nonce for per-request freshness"
        }
        return CanonicalRequestSigner.buildHeaders(
            networkId,
            method,
            uri,
            body,
            accountId,
            signer,
            requireNotNull(timestampMs),
            explicitNonce,
            publicKeyBytes,
        )
    }
}
