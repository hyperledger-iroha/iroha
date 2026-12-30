package org.hyperledger.iroha.sdk.nexus

import org.hyperledger.iroha.sdk.address.SingleKeyPayload
import org.hyperledger.iroha.sdk.address.algorithmForCurveId
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CompletionException
import java.util.concurrent.ExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicReference
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.AccountAddressErrorCode
import org.hyperledger.iroha.sdk.address.AccountAddressException
import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.address.AccountIdCommitment
import org.hyperledger.iroha.sdk.client.ClientResponse
import org.hyperledger.iroha.sdk.client.IrohaClient
import org.hyperledger.iroha.sdk.client.PipelineStatusExtractor
import org.hyperledger.iroha.sdk.client.PipelineStatusOptions
import org.hyperledger.iroha.sdk.client.TransactionFinality
import org.hyperledger.iroha.sdk.core.model.DEFAULT_TRANSACTION_TTL_MS
import org.hyperledger.iroha.sdk.core.model.Executable
import org.hyperledger.iroha.sdk.core.model.JsonValue
import org.hyperledger.iroha.sdk.core.model.TransactionPayload
import org.hyperledger.iroha.sdk.core.model.instructions.TransferWirePayloadEncoder
import org.hyperledger.iroha.sdk.crypto.Ed25519PublicKeyAdmission
import org.hyperledger.iroha.sdk.crypto.IrohaHash
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import org.hyperledger.iroha.sdk.tx.SignedTransactionHasher
import org.hyperledger.iroha.sdk.tx.norito.NoritoCodecAdapter
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter

const val NEXUS_SIGNATURE_ALGORITHM_ED25519: String = "ed25519"

/**
 * Typed error raised by [NexusAppClient]. Once submission is attempted,
 * [transactionHashHex] identifies the local transaction to reconcile.
 */
class NexusAppError @JvmOverloads constructor(
    @JvmField val code: String,
    message: String,
    cause: Throwable? = null,
    @JvmField val transactionHashHex: String? = null,
) : RuntimeException(message, cause)

/** App-role Connect dependency used by [NexusAppClient]. */
interface NexusConnectTransport {
    fun startConnect(options: NexusConnectOptions, config: NexusAppConfig): NexusConnectSession

    fun awaitApproval(session: NexusConnectSession, config: NexusAppConfig): NexusApprovedAccount

    fun requestSignature(
        session: NexusConnectSession,
        signable: NexusSignableTransaction,
        config: NexusAppConfig,
    ): NexusWalletSignature
}

/** High-level SORA Nexus app facade for Connect wallet transfer flows. */
class NexusAppClient @JvmOverloads constructor(
    private val config: NexusAppConfig,
    private val connectTransport: NexusConnectTransport? = null,
    private val codecAdapter: NoritoCodecAdapter =
        NoritoJavaCodecAdapter(config.chainDiscriminant),
    private val toriiClient: IrohaClient? = null,
) {

    fun startConnect(options: NexusConnectOptions = NexusConnectOptions()): NexusConnectSession {
        val transport = connectTransport ?: throw NexusAppError(
            "connect_transport_unavailable",
            "Connect transport is required to start a Nexus Connect session",
        )
        return transport.startConnect(options, config)
    }

    fun awaitApproval(session: NexusConnectSession): NexusApprovedAccount {
        val transport = connectTransport ?: throw NexusAppError(
            "connect_transport_unavailable",
            "Connect transport is required to await wallet approval",
        )
        val approved = transport.awaitApproval(session, config)
        if (approved.session != null) {
            throw NexusAppError(
                "approval_session_mismatch",
                "wallet approval must not replace the caller's Connect session",
            )
        }
        if (approved.accountId.isBlank()) {
            throw NexusAppError("approval_missing_account", "wallet approval did not include an account")
        }
        val accountId = requireCanonicalAccountId(
            approved.accountId,
            "wallet approval account",
        )
        for ((context, assertedAccount) in listOf(
            "configured authority" to config.authority,
            "Connect session approved account" to session.approvedAccount,
        )) {
            assertedAccount?.let {
                requireCanonicalAccountId(it, context)
            }
            if (assertedAccount != null && assertedAccount != accountId) {
                throw NexusAppError(
                    "approval_account_mismatch",
                    "$context does not match the wallet approval account",
                )
            }
        }
        val controller = requireAccountSigningKey(
            accountId,
            "wallet approval account",
            "wallet approval signingPublicKey" to approved.signingPublicKey,
            "Connect session signingPublicKey" to session.signingPublicKey,
            "config.signingPublicKey" to config.signingPublicKey,
        )
        val approvedSession = NexusConnectSession(
            sessionId = session.sessionId,
            walletLaunchUri = session.walletLaunchUri,
            appId = session.appId,
            relayUrl = session.relayUrl,
            node = session.node,
            metadata = session.metadata,
            approvedAccount = accountId,
            signingPublicKey = controller.publicKey,
        )
        return NexusApprovedAccount(
            accountId = accountId,
            signingPublicKey = controller.publicKey,
            session = approvedSession,
        )
    }

    fun buildTransferDraft(input: NexusTransferInput): NexusTransferDraft {
        config.authority?.let {
            requireCanonicalAccountId(it, "configured authority")
        }
        val authority = input.authority ?: config.authority ?: throw NexusAppError(
            "missing_authority",
            "transfer authority is required",
        )
        requireCanonicalAccountId(authority, "transfer authority")
        requireCanonicalAccountId(input.destinationAccountId, "transfer destination account")
        requireCanonicalAccountId(
            sourceAssetOwner(input.sourceAssetId),
            "transfer source asset owner",
        )
        val controller = requireAccountSigningKey(
            authority,
            "transfer authority",
            "transfer input signingPublicKey" to input.signingPublicKey,
            "config.signingPublicKey" to config.signingPublicKey,
        )
        // Keep the draft reproducible when the caller omitted either signed time field.
        val creationTimeMs = input.creationTimeMs ?: System.currentTimeMillis()
        val normalized = NexusTransferInput(
            sourceAssetId = input.sourceAssetId,
            quantity = input.quantity,
            destinationAccountId = input.destinationAccountId,
            feePayment = input.feePayment,
            creationTimeMs = creationTimeMs,
            ttlMs = input.ttlMs ?: DEFAULT_TRANSACTION_TTL_MS,
            nonce = input.nonce,
            metadata = input.metadata,
            authority = authority,
            signingPublicKey = controller.publicKey,
        )
        val instruction = TransferWirePayloadEncoder.encodeAssetTransfer(
            normalized.sourceAssetId,
            normalized.quantity,
            normalized.destinationAccountId,
        )
        val payload = TransactionPayload(
            networkId = config.networkId,
            authority = authority,
            creationTimeMs = creationTimeMs,
            executable = Executable.instructions(listOf(instruction)),
            timeToLiveMs = normalized.ttlMs,
            nonce = normalized.nonce,
            feePayment = normalized.feePayment,
            metadata = normalized.metadata.mapValues { JsonValue.string(it.value) },
        )
        val payloadBytes = codecAdapter.encodeTransaction(payload)
        val signable = NexusSignableTransaction(
            payloadBytes = payloadBytes,
            authority = authority,
            signingPublicKey = controller.publicKey,
            signatureAlgorithm = checkNotNull(algorithmForCurveId(controller.curveId)),
        )
        return NexusTransferDraft(normalized, signable)
    }

    fun requestSignature(
        session: NexusConnectSession,
        signable: NexusSignableTransaction,
    ): NexusWalletSignature {
        val transport = connectTransport ?: throw NexusAppError(
            "connect_transport_unavailable",
            "Connect transport is required to request a wallet signature",
        )
        requireCanonicalAccountId(signable.authority, "signable authority")
        config.authority?.let {
            requireCanonicalAccountId(it, "configured authority")
        }
        session.approvedAccount?.let {
            requireCanonicalAccountId(it, "Connect session approved account")
        }
        for ((context, assertedAccount) in listOf(
            "configured authority" to config.authority,
            "Connect session approved account" to session.approvedAccount,
        )) {
            if (assertedAccount != null && assertedAccount != signable.authority) {
                throw NexusAppError(
                    "approval_account_mismatch",
                    "$context does not match the signable authority",
                )
            }
        }
        val controller = requireAccountSigningKey(
            signable.authority,
            "signable authority",
            "signable signingPublicKey" to signable.signingPublicKey,
            "Connect session signingPublicKey" to session.signingPublicKey,
            "config.signingPublicKey" to config.signingPublicKey,
        )
        val algorithm = requireTransactionSigner(controller, signable)
        val signature = transport.requestSignature(session, signable, config)
        verifyWalletSignature(algorithm, signable, signature)
        return signature
    }

    fun finalizeAndSubmit(
        signable: NexusSignableTransaction,
        signature: NexusWalletSignature,
        options: NexusFinalizeOptions = NexusFinalizeOptions(),
    ): NexusTransferReceipt {
        val controller = requireAccountSigningKey(
            signable.authority,
            "signable authority",
            "signable signingPublicKey" to signable.signingPublicKey,
            "config.signingPublicKey" to config.signingPublicKey,
        )
        val algorithm = requireTransactionSigner(controller, signable)
        verifyWalletSignature(algorithm, signable, signature)

        val signed = SignedTransaction.builder()
            .setEncodedPayload(signable.payloadBytes)
            .setSignature(signature.signature)
            // The authority's single-key witness (spec section 5.2); the checks above bind it.
            .setAuthorityWitness(AuthorityWitness.single(algorithm, controller.publicKey))
            .setSchemaName(codecAdapter.schemaName())
            .build()
        val transactionHashHex = SignedTransactionHasher.hashHex(signed)
        val client = toriiClient ?: throw NexusAppError(
            "torii_client_unavailable",
            "Torii client is required to submit a signed Nexus transfer",
        )
        val (submission, finalStatus) = submitNexusTransaction(
            transactionHashHex,
            options,
            submit = { client.submitTransaction(signed) },
            waitForStatus = { client.waitForTransactionStatus(transactionHashHex, it) },
        )
        return NexusTransferReceipt(transactionHashHex, signed, submission, finalStatus)
    }

    fun transferWithWallet(
        session: NexusConnectSession,
        input: NexusTransferInput,
        options: NexusFinalizeOptions = NexusFinalizeOptions(),
    ): NexusTransferReceipt {
        for ((context, account) in listOf(
            "Connect session approved account" to session.approvedAccount,
            "transfer authority" to input.authority,
            "configured authority" to config.authority,
        )) {
            account?.let { requireCanonicalAccountId(it, context) }
        }
        val authority = input.authority
            ?: session.approvedAccount
            ?: config.authority
            ?: throw NexusAppError("missing_authority", "transfer authority is required")
        if (session.approvedAccount != null && input.authority != null && session.approvedAccount != input.authority) {
            throw NexusAppError(
                "approval_account_mismatch",
                "transfer authority does not match the approved wallet account",
            )
        }
        val controller = requireAccountSigningKey(
            authority,
            "transfer authority",
            "transfer input signingPublicKey" to input.signingPublicKey,
            "Connect session signingPublicKey" to session.signingPublicKey,
            "config.signingPublicKey" to config.signingPublicKey,
        )
        val draft = buildTransferDraft(
            NexusTransferInput(
                sourceAssetId = input.sourceAssetId,
                quantity = input.quantity,
                destinationAccountId = input.destinationAccountId,
                feePayment = input.feePayment,
                creationTimeMs = input.creationTimeMs,
                ttlMs = input.ttlMs,
                nonce = input.nonce,
                metadata = input.metadata,
                authority = authority,
                signingPublicKey = controller.publicKey,
            ),
        )
        val walletSignature = requestSignature(session, draft.signable)
        return finalizeAndSubmit(draft.signable, walletSignature, options)
    }

    private fun requireCanonicalAccountId(value: String, context: String): String {
        if (value != value.trim()) {
            throw NexusAppError(
                "invalid_account_id",
                "$context must be an exact canonical I105 account for chain discriminant ${config.chainDiscriminant}",
            )
        }
        val address = try {
            AccountAddress.parseEncoded(
                value,
                config.chainDiscriminant,
            )
        } catch (error: Exception) {
            throw NexusAppError(
                "invalid_account_id",
                "$context must be an exact canonical I105 account for chain discriminant ${config.chainDiscriminant}",
                error,
            )
        }
        val canonical = try {
            address.toI105(config.chainDiscriminant)
        } catch (error: Exception) {
            throw NexusAppError(
                "invalid_account_id",
                "$context could not be rendered for chain discriminant ${config.chainDiscriminant}",
                error,
            )
        }
        if (canonical != value) {
            throw NexusAppError(
                "invalid_account_id",
                "$context must use its exact canonical I105 representation",
            )
        }
        return value
    }

    /**
     * The signing key of single-key [accountId]: every supplied key in [sources] must be the key
     * the ID commits to (`specs/account_id_commitment.md` section 5.1), and at least one must be
     * supplied. The ID holds no key, so the returned key is a supplied one.
     */
    private fun requireAccountSigningKey(
        accountId: String,
        context: String,
        vararg sources: Pair<String, ByteArray?>,
    ): SingleKeyPayload {
        val address = try {
            AccountAddress.parseEncoded(
                requireCanonicalAccountId(accountId, context),
                config.chainDiscriminant,
            )
        } catch (error: NexusAppError) {
            throw error
        } catch (error: Exception) {
            throw NexusAppError(
                "missing_signing_public_key",
                "$context must name one signing-key account",
                error,
            )
        }
        return boundNexusSigningKey(address, context, sources)
    }

    private fun requireTransactionSigner(controller: SingleKeyPayload, signable: NexusSignableTransaction): SigningAlgorithm {
        val algorithm = nexusSigningAlgorithm(signable.signatureAlgorithm)
        if (algorithmForCurveId(controller.curveId) != algorithm.wireName) {
            throw NexusAppError("unsupported_signature_algorithm", "Transaction algorithm does not match its authority")
        }
        val payload = try {
            val bytes = signable.payloadBytes
            codecAdapter.decodeTransaction(bytes).also { decoded ->
                if (!codecAdapter.encodeTransaction(decoded).contentEquals(bytes)) {
                    throw NexusAppError("invalid_signature", "Wallet transaction payload is not canonical")
                }
            }
        } catch (error: org.hyperledger.iroha.sdk.tx.norito.NoritoException) {
            throw NexusAppError("invalid_signature", "Wallet transaction payload is malformed", error)
        }
        if (payload.authority != signable.authority || payload.networkId != config.networkId ||
            (config.authority != null && config.authority != payload.authority)) {
            throw NexusAppError("approval_account_mismatch", "Transaction payload does not match the authorized account and network")
        }
        return algorithm
    }

    private fun sourceAssetOwner(sourceAssetId: String): String {
        val parts = sourceAssetId.split('#', limit = 4)
        if (parts.size !in 2..3 || parts[1].isEmpty()) {
            throw NexusAppError(
                "invalid_account_id",
                "transfer source asset must contain one canonical owner account",
            )
        }
        if (parts.size == 3 && !isCanonicalDataspaceScope(parts[2])) {
            throw NexusAppError(
                "invalid_account_id",
                "transfer source asset scope must be a canonical dataspace:<u64> suffix",
            )
        }
        return parts[1]
    }

    private fun isCanonicalDataspaceScope(scope: String): Boolean {
        val prefix = "dataspace:"
        if (!scope.startsWith(prefix)) return false
        val value = scope.substring(prefix.length)
        if (value.isEmpty() || value.any { it !in '0'..'9' }) return false
        if (value.length > 1 && value[0] == '0') return false
        val maxU64 = "18446744073709551615"
        return value.length < maxU64.length ||
            (value.length == maxU64.length && value <= maxU64)
    }
}

private fun validateEd25519PublicKey(publicKey: ByteArray) {
    if (!Ed25519PublicKeyAdmission.isValid(publicKey)) {
        throw NexusAppError(
            "invalid_signing_public_key",
            "Ed25519 signing public key must be a canonical point in the prime-order subgroup",
        )
    }
}

private fun verifyWalletSignature(algorithm: SigningAlgorithm, signable: NexusSignableTransaction, signature: NexusWalletSignature) {
    if (signature.algorithm != algorithm.wireName) {
        throw NexusAppError("unsupported_signature_algorithm", "Wallet signature algorithm does not match the transaction authority")
    }
    if (signature.signature.isEmpty() || !NativeSignerBridge.verifyDetached(
            algorithm, signable.signingPublicKey, IrohaHash.prehash(signable.payloadBytes), signature.signature
        )) {
        throw NexusAppError("invalid_signature", "Wallet signature does not verify for this transaction payload and authority")
    }
}

/** Submit once and reconcile that exact local identity before returning a final status. */
internal fun submitNexusTransaction(
    transactionHashHex: String,
    options: NexusFinalizeOptions,
    submit: () -> CompletableFuture<ClientResponse>,
    waitForStatus: (PipelineStatusOptions?) -> CompletableFuture<Map<String, Any>>,
): Pair<ClientResponse, Map<String, Any>?> {
    val submission = clientOperation(
        transactionHashHex, "submit_failed", "failed to submit signed transfer to Torii",
    ) {
        checkNexusInterruption()
        val response = checkNotNull(awaitNexusResult(submit())) { "Torii returned no submission response" }
        check(response.statusCode == 202 && response.rejectCode == null) {
            "Torii did not acknowledge admission (HTTP ${response.statusCode})"
        }
        response
    }
    val submittedHash = submission.hashHex()
    if (submittedHash != null && submittedHash != transactionHashHex) {
        throw NexusAppError(
            "transaction_hash_mismatch",
            "Torii returned transaction hash $submittedHash but local hash is $transactionHashHex",
            transactionHashHex = transactionHashHex,
        )
    }
    if (!options.waitForFinalStatus) return submission to null

    // Delegated clients may ignore the polling budget or return a completed
    // future after blocking synchronously. The budget starts after admission.
    val timeout = PipelineStatusOptions.resolve(options.pipelineStatusOptions).timeoutMillis
        ?.let(TimeUnit.MILLISECONDS::toNanos)
    val started = System.nanoTime()
    fun remainingNanos(): Long? {
        // A completed future can return immediately despite a pending interrupt.
        checkNexusInterruption()
        if (timeout == null) return null
        val remaining = timeout - (System.nanoTime() - started)
        if (remaining <= 0) throw TimeoutException("transaction status deadline elapsed")
        return remaining
    }
    val finalStatus = clientOperation(
        transactionHashHex, "status_wait_failed", "failed while waiting for Torii pipeline status",
    ) {
        remainingNanos()
        val polling = options.pipelineStatusOptions
        val observer = AtomicReference(polling?.observer)
        val caller = Thread.currentThread()
        fun observing(): Boolean = observer.get() != null && !caller.isInterrupted &&
            (timeout == null || System.nanoTime() - started < timeout)
        // A delegated client can reuse a mutable observation as its final result.
        // Give application code the same immutable snapshots as the built-in poller.
        val delegated = if (polling?.observer == null) polling else PipelineStatusOptions(
            polling.intervalMillis, polling.timeoutMillis, polling.maxAttempts,
        ) { kind, payload, attempt ->
            if (observing()) {
                val snapshot = if (payload.isEmpty()) {
                    emptyMap()
                } else {
                    PipelineStatusExtractor.normalizeGlobalStatus(payload, transactionHashHex)
                }
                if (observing()) observer.get()?.onStatus(kind, snapshot, attempt)
            }
        }
        val observation = try {
            awaitNexusResult(waitForStatus(delegated), ::remainingNanos, onCancel = { observer.set(null) })
        } finally {
            observer.set(null)
        }
        remainingNanos()
        val snapshot = try {
            TransactionFinality.appliedSnapshot(observation, transactionHashHex)
        } catch (error: IllegalStateException) {
            remainingNanos()
            throw NexusAppError(
                "status_wait_non_applied",
                "Torii status waiter returned without authoritative Applied execution finality",
                error,
                transactionHashHex,
            )
        }
        remainingNanos()
        snapshot
    }
    return submission to finalStatus
}

private fun checkNexusInterruption() {
    if (Thread.currentThread().isInterrupted) throw InterruptedException("Nexus transaction interrupted")
}

/** Stop this wait only. Cancelling a future cannot undo a dispatched transaction. */
private fun <T> awaitNexusResult(
    pending: CompletableFuture<T>,
    remainingNanos: () -> Long? = { null },
    onCancel: () -> Unit = {},
): T {
    try {
        val remaining = remainingNanos()
        return if (remaining == null) pending.get() else pending.get(remaining, TimeUnit.NANOSECONDS)
    } catch (failure: Exception) {
        if (failure is InterruptedException || failure is TimeoutException) {
            // get() clears the interrupt flag. Stop callbacks before cancel() can re-enter the waiter.
            onCancel()
            try {
                pending.cancel(false)
            } catch (cleanup: Exception) {
                if (cleanup !== failure) failure.addSuppressed(cleanup)
            }
        }
        throw failure
    }
}

private fun <T> clientOperation(hash: String, code: String, message: String, block: () -> T): T {
    try {
        return block()
    } catch (ex: Exception) {
        if (ex is InterruptedException) Thread.currentThread().interrupt()
        if (ex is NexusAppError && ex.transactionHashHex == hash) throw ex
        val cause = if (ex is CompletionException || ex is ExecutionException) ex.cause ?: ex else ex
        throw NexusAppError(code, "$message: ${cause.message ?: cause.javaClass.simpleName}", cause, hash)
    }
}


/** Validates all supplied signing keys against the account approved for a Nexus transaction. */
fun requireNexusSigningKey(address: AccountAddress, context: String, vararg keys: ByteArray?): SingleKeyPayload =
    boundNexusSigningKey(address, context, keys.map { "signing public key" to it }.toTypedArray())

private fun boundNexusSigningKey(
    address: AccountAddress,
    context: String,
    sources: Array<out Pair<String, ByteArray?>>,
): SingleKeyPayload {
    val algorithm = AccountIdCodec.singleKeyAlgorithm(address) ?: throw NexusAppError(
        "missing_signing_public_key",
        "$context must name one signing-key account",
    )
    val curveId = AccountIdCommitment.curveIdOf(algorithm)
    var signingKey: ByteArray? = null
    for ((field, value) in sources) {
        if (value == null) continue
        if (curveId == 0x01) validateEd25519PublicKey(value)
        val binds = try {
            AccountIdCodec.bindsSingleKey(address, algorithm, value)
        } catch (error: AccountAddressException) {
            if (error.code == AccountAddressErrorCode.NATIVE_BRIDGE_UNAVAILABLE) {
                throw NexusAppError(
                    "missing_signing_public_key",
                    "$field could not be checked against $context",
                    error,
                )
            }
            false
        }
        if (!binds) {
            throw NexusAppError(
                "approval_account_mismatch",
                "$field does not control $context",
            )
        }
        if (signingKey == null) signingKey = value
    }
    if (signingKey == null) {
        throw NexusAppError(
            "missing_signing_public_key",
            "$context did not provide a signing public key",
        )
    }
    return SingleKeyPayload(curveId, signingKey)
}
