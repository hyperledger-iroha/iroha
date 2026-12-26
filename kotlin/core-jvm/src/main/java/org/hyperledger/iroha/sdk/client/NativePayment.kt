package org.hyperledger.iroha.sdk.client

import java.nio.CharBuffer
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executor
import java.util.concurrent.atomic.AtomicBoolean
import org.hyperledger.iroha.sdk.core.model.NetworkId

/**
 * Local custody, network and resource settings. Keys and tokens are passed separately.
 * The allocation budget covers native bridge input snapshots and retained output
 * bytes. The SDK owns its storage separately.
 */
class NativePaymentSessionConfiguration @JvmOverloads constructor(
    networkId: NetworkId, chainId: String, authority: String, accountChainDiscriminant: Int,
    toriiUrl: String, signingAlgorithm: String, journals: String, finalityCheckpoints: String,
    allocationBudgetBytes: Long = 134_217_728L, retainedDecisions: Long = 64L,
    maxAcceptedCalls: Int = 4, maxBlockingWorkers: Int = 2,
) {
    private val encoded: ByteArray
    init {
        text(chainId, 1024); text(authority, 16384); text(toriiUrl, 8192)
        text(signingAlgorithm, 64); text(journals, 4096); text(finalityCheckpoints, 4096)
        require(accountChainDiscriminant in 1..65535 && allocationBudgetBytes in 1..0xFFFF_FFFFL)
        require(retainedDecisions in 3..0xFFFF_FFFFL && maxAcceptedCalls in 1..64 && maxBlockingWorkers in 1..8)
        encoded = json(mapOf("network_id" to networkId.literal, "chain_id" to chainId, "authority" to authority,
            "account_chain_discriminant" to accountChainDiscriminant, "torii_url" to toriiUrl,
            "signing_algorithm" to signingAlgorithm, "journals" to journals, "finality_checkpoints" to finalityCheckpoints,
            "allocation_budget_bytes" to allocationBudgetBytes, "retained_decisions" to retainedDecisions,
            "max_accepted_calls" to maxAcceptedCalls, "max_blocking_workers" to maxBlockingWorkers))
    }
    @JvmSynthetic internal fun bytes(): ByteArray = encoded.copyOf()
}

/** One finite observation. Retry of authenticated rejection requires an explicit submit authorization. */
class NativePaymentRunOptions @JvmOverloads constructor(
    observationTimeoutMilliseconds: Long = 30_000L, pollIntervalMilliseconds: Long = 500L,
    maxFinalityProofReads: Int = 64,
    @JvmField val retransmitIdenticalBytes: Boolean = false,
    @JvmField val retryRejectedStep: Boolean = false,
) {
    private val encoded: ByteArray
    init {
        require(observationTimeoutMilliseconds in 1..0xFFFF_FFFFL && pollIntervalMilliseconds in 1..0xFFFF_FFFFL)
        require(maxFinalityProofReads in 1..65535)
        encoded = json(mapOf("observation_timeout_ms" to observationTimeoutMilliseconds,
            "poll_interval_ms" to pollIntervalMilliseconds, "max_finality_proof_reads" to maxFinalityProofReads,
            "retransmit_identical_bytes" to retransmitIdenticalBytes, "retry_rejected_step" to retryRejectedStep))
    }
    @JvmSynthetic internal fun bytes(): ByteArray = encoded.copyOf()
}
private fun json(value: Map<String, Any?>): ByteArray = JsonEncoder.encode(value).toByteArray(StandardCharsets.UTF_8)
private fun text(value: String, maximum: Int): ByteArray {
    require(value.isNotEmpty() && value.length <= maximum) { "Invalid payment text length" }
    val buffer = StandardCharsets.UTF_8.newEncoder().onMalformedInput(CodingErrorAction.REPORT)
        .onUnmappableCharacter(CodingErrorAction.REPORT).encode(CharBuffer.wrap(value))
    require(buffer.remaining() <= maximum) { "Invalid payment text byte length" }
    return ByteArray(buffer.remaining()).also { buffer.get(it) }
}
private fun snapshot(bytes: ByteArray, maximum: Int, allowEmpty: Boolean = false): ByteArray {
    require(bytes.size <= maximum && (allowEmpty || bytes.isNotEmpty())) { "Invalid payment byte length" }
    return bytes.copyOf()
}
private inline fun <T> snapshots(values: List<Pair<ByteArray, Int>>, body: (List<ByteArray>) -> T): T {
    val owned = ArrayList<ByteArray>(values.size)
    try {
        for ((bytes, maximum) in values) owned.add(snapshot(bytes, maximum))
        return body(owned)
    } finally { owned.forEach { it.fill(0) } }
}

/** Serializes short handle operations; never holds a monitor across the blocking wait. */
internal class NativePaymentOwner(handle: Long, val kind: PaymentOwnerKind, val backend: NativePaymentBackend) : AutoCloseable {
    private var handle: Long = paymentHandle(handle)
    @Synchronized fun <T> useHandle(body: (Long) -> T): T {
        if (handle == 0L) throw NativePaymentException(-2)
        return body(handle)
    }
    override fun close() {
        val original = synchronized(this) { val original = handle; handle = 0; original }
        if (original != 0L) backend.close(original, kind)
    }
    fun closeQuietly() { try { close() } catch (_: RuntimeException) {} }
    fun cancel() { try { useHandle { backend.cancel(it) } } catch (_: RuntimeException) {} }
    fun waitOwned(): Long {
        val original = useHandle { it }
        try { return backend.wait(original) } finally { closeQuietly() }
    }
}

/** Rust-owned pending journals and authenticated checkpoints. Close explicitly with use/try-with-resources. */
class NativePaymentSession private constructor(private val owner: NativePaymentOwner, private val executor: Executor) : AutoCloseable {
    /** Bind complete canonical SettleAtomic and fee JSON without submitting a transaction. */
    fun payment(intentJson: ByteArray, feeJson: ByteArray): NativePaymentOperation =
        snapshots(listOf(intentJson to 1024 * 1024, feeJson to 1024 * 1024)) { values ->
            NativePaymentOperation.owned(owner.useHandle { owner.backend.payment(it, values[0], values[1]) }, owner.backend, executor)
        }
    /** Rust constructs the complete linked reverse terms; expiry is canonical positive u64 decimal text. */
    fun fullReturn(original: NativePaymentVerifiedReceipt, expiryHeight: String, feeJson: ByteArray): NativePaymentOperation {
        val expiry = text(expiryHeight, 20)
        try {
            return snapshots(listOf(feeJson to 1024 * 1024)) { values ->
                NativePaymentOperation.owned(owner.useHandle { session -> original.useWith(owner.backend) { receipt ->
                    owner.backend.fullReturn(session, receipt, expiry, values[0])
                } }, owner.backend, executor)
            }
        } finally { expiry.fill(0) }
    }
    override fun close() = owner.close()
    companion object {
        /**
         * Retain the same independent 32-byte finality key to reopen the encrypted
         * per-payment checkpoints. Caller-managed secret copies have no erasure guarantee.
         */
        @JvmStatic fun open(configuration: NativePaymentSessionConfiguration, signedGenesis: ByteArray,
                            pinsJson: ByteArray, softwareKey: ByteArray, bearerToken: ByteArray, finalityKey: ByteArray,
                            executor: Executor): NativePaymentSession =
            openWithBackend(configuration, signedGenesis, pinsJson, softwareKey, bearerToken, finalityKey, executor, JniNativePaymentBackend.requireAvailable())
        @JvmSynthetic internal fun openWithBackend(configuration: NativePaymentSessionConfiguration, signedGenesis: ByteArray,
            pinsJson: ByteArray, softwareKey: ByteArray, bearerToken: ByteArray, finalityKey: ByteArray, executor: Executor,
            backend: NativePaymentBackend): NativePaymentSession {
            require(finalityKey.size == 32 && finalityKey.any { it != 0.toByte() }) {
                "The finality key must be a nonzero 32-byte value"
            }
            return snapshots(listOf(
                signedGenesis to 8 * 1024 * 1024,
                pinsJson to 1024 * 1024,
                softwareKey to 16384,
                finalityKey to 32,
            )) { (genesis, pins, key, checkpointKey) ->
                val token = snapshot(bearerToken, 65536, true)
                val config = configuration.bytes()
                try {
                    val handle = backend.session(config, genesis, pins, key, token, checkpointKey)
                    NativePaymentSession(NativePaymentOwner(handle, PaymentOwnerKind.SESSION, backend), executor)
                } finally {
                    config.fill(0)
                    token.fill(0)
                }
            }
        }
    }
}

/** One exact Rust payment identity. No Kotlin phase engine or historical recovery is introduced. */
class NativePaymentOperation private constructor(private val owner: NativePaymentOwner, private val executor: Executor) : AutoCloseable {
    fun id(): String {
        val bytes = owner.useHandle { owner.backend.operationId(it) }
        if (bytes.size != 64 || bytes.any { it.toInt() !in 48..57 && it.toInt() !in 97..102 }) throw NativePaymentException(-100)
        return String(bytes, StandardCharsets.US_ASCII)
    }
    /** Informational exact native return terms, absent for an ordinary payment. */
    fun returnTermsJson(): ByteArray? = owner.useHandle { owner.backend.returnTerms(it)?.copyOf() }
    fun submit(options: NativePaymentRunOptions): CompletableFuture<NativePaymentOutcome> = run(PaymentAction.SUBMIT, options)
    fun resume(options: NativePaymentRunOptions): CompletableFuture<NativePaymentOutcome> = run(PaymentAction.RESUME, options)
    /** Only observe this pending identity; never authorize a replacement or retransmission. */
    fun recover(options: NativePaymentRunOptions): CompletableFuture<NativePaymentOutcome> = run(PaymentAction.RECOVER, options)
    private fun run(action: PaymentAction, options: NativePaymentRunOptions): CompletableFuture<NativePaymentOutcome> {
        require(action == PaymentAction.SUBMIT || !options.retryRejectedStep)
        require(action != PaymentAction.RECOVER || !options.retransmitIdenticalBytes)
        val bytes = options.bytes()
        val call = try { NativePaymentOwner(owner.useHandle { owner.backend.start(it, action, bytes) }, PaymentOwnerKind.CALL, owner.backend) }
        finally { bytes.fill(0) }
        val result = PaymentFuture(call)
        try {
            executor.execute {
                try {
                    val outcome = NativePaymentOutcome.owned(call.waitOwned(), call.backend)
                    result.deliver(outcome)
                } catch (failure: Throwable) { result.fail(failure) }
            }
        } catch (failure: RuntimeException) { call.closeQuietly(); result.fail(failure) }
        return result
    }
    override fun close() = owner.close()
    companion object {
        @JvmSynthetic internal fun owned(handle: Long, backend: NativePaymentBackend, executor: Executor) =
            NativePaymentOperation(NativePaymentOwner(handle, PaymentOwnerKind.OPERATION, backend), executor)
    }
}

/** Standard Future cancellation ends managed observation; accepted native workers retain all custody until teardown. */
private class PaymentFuture(private val call: NativePaymentOwner) : CompletableFuture<NativePaymentOutcome>() {
    // CompletableFuture runs dependent callbacks inline, including callbacks that
    // drain the wait executor. Claim completion and notify Rust before publishing
    // cancellation. No lock is held while running application callbacks.
    private val claimed = AtomicBoolean()

    override fun cancel(mayInterruptIfRunning: Boolean): Boolean {
        if (!claimed.compareAndSet(false, true)) return isCancelled
        try {
            call.cancel()
        } finally {
            super.cancel(false)
        }
        return isCancelled
    }

    fun deliver(outcome: NativePaymentOutcome) {
        if (!claimed.compareAndSet(false, true) || !super.complete(outcome)) outcome.close()
    }

    fun fail(failure: Throwable) {
        if (claimed.compareAndSet(false, true)) super.completeExceptionally(failure)
    }

    override fun complete(value: NativePaymentOutcome): Boolean = false
    override fun completeExceptionally(ex: Throwable): Boolean = false
    override fun obtrudeValue(value: NativePaymentOutcome) { throw UnsupportedOperationException("Native payment completion is owned by Rust") }
    override fun obtrudeException(ex: Throwable) { throw UnsupportedOperationException("Native payment completion is owned by Rust") }
}

/** Owns original typed native failures until closed. Informational JSON never creates a receipt capability. */
class NativePaymentOutcome private constructor(private val owner: NativePaymentOwner) : AutoCloseable {
    fun infoJson(): ByteArray = owner.useHandle { owner.backend.info(it).copyOf() }
    fun receipt(): NativePaymentVerifiedReceipt? {
        val receipt = paymentHandle(owner.useHandle { owner.backend.receipt(it) }, true)
        return if (receipt == 0L) null else NativePaymentVerifiedReceipt.owned(receipt, owner.backend)
    }
    /** Obtain a linked success only from the original native capability owner. */
    fun linkedReturn(): NativePaymentVerifiedReturn? {
        val linked = paymentHandle(owner.useHandle { owner.backend.linkedReturn(it) }, true)
        return if (linked == 0L) null else NativePaymentVerifiedReturn.owned(linked, owner.backend)
    }
    override fun close() = owner.close()
    companion object {
        @JvmSynthetic internal fun owned(handle: Long, backend: NativePaymentBackend) =
            NativePaymentOutcome(NativePaymentOwner(handle, PaymentOwnerKind.OUTCOME, backend))
    }
}

/** Native-verified original/reverse link. JSON never recreates it or alters the original settlement. */
class NativePaymentVerifiedReturn private constructor(private val owner: NativePaymentOwner) : AutoCloseable {
    fun original(): NativePaymentVerifiedReceipt = NativePaymentVerifiedReceipt.owned(
        owner.useHandle { owner.backend.linkedReceipt(it, true) }, owner.backend)
    fun reverse(): NativePaymentVerifiedReceipt = NativePaymentVerifiedReceipt.owned(
        owner.useHandle { owner.backend.linkedReceipt(it, false) }, owner.backend)
    fun linkJson(): ByteArray = owner.useHandle { owner.backend.returnLink(it).copyOf() }
    override fun close() = owner.close()
    companion object {
        /** Independently verify exact return terms in Rust using two original native receipt capabilities. */
        @JvmStatic fun verify(original: NativePaymentVerifiedReceipt, reverse: NativePaymentVerifiedReceipt,
                              expiryHeight: String, feeJson: ByteArray): NativePaymentVerifiedReturn {
            val expiry = text(expiryHeight, 20)
            try {
                return snapshots(listOf(feeJson to 1024 * 1024)) { values ->
                    original.usePair(reverse) { backend, first, second ->
                        owned(backend.verifyReturn(first, second, expiry, values[0]), backend)
                    }
                }
            } finally { expiry.fill(0) }
        }
        @JvmSynthetic internal fun owned(handle: Long, backend: NativePaymentBackend) =
            NativePaymentVerifiedReturn(NativePaymentOwner(handle, PaymentOwnerKind.LINKED_RETURN, backend))
    }
}

/** Opaque successful-execution authority. Evidence/JSON cannot be used to construct this owner. */
class NativePaymentVerifiedReceipt private constructor(private val owner: NativePaymentOwner) : AutoCloseable {
    fun transactionHash(): String = String(projection(0), StandardCharsets.UTF_8)
    fun settlementJson(): ByteArray = projection(1)
    fun feesJson(): ByteArray = projection(2)
    fun executionEvidence(): ByteArray = projection(3)
    private fun projection(kind: Int) = owner.useHandle { owner.backend.projection(it, kind).copyOf() }
    @JvmSynthetic internal fun <T> useWith(backend: NativePaymentBackend, body: (Long) -> T): T {
        require(backend === owner.backend) { "Receipt and inbox have different native bindings" }
        return owner.useHandle(body)
    }
    @JvmSynthetic internal fun <T> usePair(other: NativePaymentVerifiedReceipt, body: (NativePaymentBackend, Long, Long) -> T): T {
        require(owner.backend === other.owner.backend) { "Receipts have different native bindings" }
        // One short pair admission lock prevents inverse-order verification calls
        // from deadlocking. JVM monitors also permit the same owner twice.
        return synchronized(pairLock) {
            owner.useHandle { first -> other.owner.useHandle { second -> body(owner.backend, first, second) } }
        }
    }
    override fun close() = owner.close()
    companion object {
        private val pairLock = Any()
        @JvmSynthetic internal fun owned(handle: Long, backend: NativePaymentBackend) =
            NativePaymentVerifiedReceipt(NativePaymentOwner(handle, PaymentOwnerKind.RECEIPT, backend))
    }
}

/** Independently pinned trust and terms with one consecutive bounded proof per call. */
class NativePaymentReceiver private constructor(private val owner: NativePaymentOwner) : AutoCloseable {
    fun verifyNext(proof: ByteArray): NativePaymentOutcome = verify(proof, false)
    fun verifyReceipt(executionEvidence: ByteArray): NativePaymentOutcome = verify(executionEvidence, true)
    private fun verify(bytes: ByteArray, execution: Boolean): NativePaymentOutcome =
        snapshots(listOf(bytes to 36 * 1024 * 1024)) { values ->
            NativePaymentOutcome.owned(owner.useHandle { owner.backend.verify(it, values[0], execution) }, owner.backend)
        }
    override fun close() = owner.close()
    companion object {
        @JvmStatic fun open(signedGenesis: ByteArray, pinsJson: ByteArray, expectedIntentJson: ByteArray,
            expectedTransactionHash: String?, allocationBudgetBytes: Long, accountChainDiscriminant: Int): NativePaymentReceiver =
            openWithBackend(signedGenesis, pinsJson, expectedIntentJson, expectedTransactionHash, allocationBudgetBytes,
                accountChainDiscriminant, JniNativePaymentBackend.requireAvailable())
        @JvmSynthetic internal fun openWithBackend(signedGenesis: ByteArray, pinsJson: ByteArray, expectedIntentJson: ByteArray,
            expectedTransactionHash: String?, allocationBudgetBytes: Long, accountChainDiscriminant: Int,
            backend: NativePaymentBackend): NativePaymentReceiver {
            require(allocationBudgetBytes in 1..0xFFFF_FFFFL && accountChainDiscriminant in 1..65535)
            expectedTransactionHash?.let { text(it, 128) }
            val options = json(mapOf("expected_transaction_hash" to expectedTransactionHash,
                "allocation_budget_bytes" to allocationBudgetBytes, "account_chain_discriminant" to accountChainDiscriminant))
            return snapshots(listOf(signedGenesis to 8 * 1024 * 1024, pinsJson to 1024 * 1024, expectedIntentJson to 1024 * 1024)) { values ->
                NativePaymentReceiver(NativePaymentOwner(backend.receiver(options, values[0], values[1], values[2]), PaymentOwnerKind.RECEIVER, backend))
            }
        }
    }
}

/** Original durable credit status; callers do not perform a second managed balance increment. */
enum class NativePaymentCreditStatus { RECORDED, ALREADY_RECORDED_NOTIFICATION_PENDING, ALREADY_RECORDED_ACKNOWLEDGED }

/** Receiver-owned exactly-once credit and pending notification journal. Close explicitly. */
class NativePaymentInbox private constructor(private val owner: NativePaymentOwner) : AutoCloseable {
    private fun <T> mapped(receipt: NativePaymentVerifiedReceipt, customer: String, destination: String, body: (Long, Long, ByteArray, ByteArray) -> T): T {
        val customerBytes = text(customer, 1024); val destinationBytes = text(destination, 16384)
        return owner.useHandle { inbox -> receipt.useWith(owner.backend) { proof -> body(inbox, proof, customerBytes, destinationBytes) } }
    }
    fun credit(receipt: NativePaymentVerifiedReceipt, customer: String, destinationAsset: String): NativePaymentCreditStatus {
        val status = mapped(receipt, customer, destinationAsset, owner.backend::credit)
        return when (status) {
            0 -> NativePaymentCreditStatus.RECORDED
            1 -> NativePaymentCreditStatus.ALREADY_RECORDED_NOTIFICATION_PENDING
            2 -> NativePaymentCreditStatus.ALREADY_RECORDED_ACKNOWLEDGED
            else -> throw NativePaymentException(-100)
        }
    }
    fun pendingNotification(receipt: NativePaymentVerifiedReceipt, customer: String, destinationAsset: String): ByteArray? =
        mapped(receipt, customer, destinationAsset, owner.backend::notification)?.copyOf()
    fun acknowledge(receipt: NativePaymentVerifiedReceipt, customer: String, destinationAsset: String) =
        mapped(receipt, customer, destinationAsset, owner.backend::acknowledge)
    override fun close() = owner.close()
    companion object {
        @JvmStatic fun open(path: String, allocationBudgetBytes: Long, accountChainDiscriminant: Int): NativePaymentInbox =
            openWithBackend(path, allocationBudgetBytes, accountChainDiscriminant, JniNativePaymentBackend.requireAvailable())
        @JvmSynthetic internal fun openWithBackend(path: String, allocationBudgetBytes: Long, accountChainDiscriminant: Int,
            backend: NativePaymentBackend): NativePaymentInbox {
            text(path, 4096); require(allocationBudgetBytes in 1..0xFFFF_FFFFL && accountChainDiscriminant in 1..65535)
            val options = json(mapOf("path" to path, "allocation_budget_bytes" to allocationBudgetBytes,
                "account_chain_discriminant" to accountChainDiscriminant))
            return NativePaymentInbox(NativePaymentOwner(backend.inbox(options), PaymentOwnerKind.INBOX, backend))
        }
    }
}
