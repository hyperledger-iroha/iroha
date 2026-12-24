// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
package org.hyperledger.iroha.sdk.offline.wallet

import java.io.Closeable
import java.util.concurrent.atomic.AtomicLong
import org.hyperledger.iroha.sdk.client.ToriiKagemushaWalletLoadSelectionV1

/** Native failure; -4 means the authenticated operation/Λ/Ω artifact loader is unavailable. */
class KagemushaWalletExceptionV1(
    @JvmField val status: Int,
    @JvmField val reason: Int = -1,
    @JvmField val platformCode: Int = 0,
) : IllegalStateException("KAGEMUSHA native status $status (reason $reason, platform $platformCode)") {
    /** Closed support cause, when this status/reason pair is recognized; raw fields are retained. */
    @JvmField val invalidReason: KagemushaWalletInvalidReasonV1? =
        KagemushaWalletInvalidReasonV1.fromNative(status, reason)

    companion object {
        /** Invalid input/state or malformed callback result; not a completion or retry decision. */
        const val INVALID = -1
        /** There is deliberately no structural verifier or software-key fallback. */
        const val ARTIFACTS_UNAVAILABLE = -4
        /**
         * The current wallet head still needs its local lineage fold before this operation.
         * A Send or Unload review has not approved or debited value; retry after Native reports
         * a folded head. This status does not replace Native's checks on the next review.
         */
        const val FOLD_REQUIRED = -8
        /**
         * Design §5.3 runtime capacity refusal: free custody storage does not cover the operation.
         * Refused before commit; nothing debited or credited. Retry after freeing storage.
         */
        const val NOT_ENOUGH_STORAGE = -12
        /**
         * Design §5.3 runtime capacity refusal: available memory does not cover the installed
         * relations' peak proving memory. Refused before commit; never a device verdict.
         */
        const val NOT_ENOUGH_MEMORY = -14
        /**
         * The wallet's locally installed blacklist lists the counterparty: a payer refusing to pay
         * a listed receiver, or a receiver refusing to request or accept money from a listed payer.
         * Refused before any mutation; nothing debited, issued or credited.
         */
        const val BLOCKED = -15
        /** Native output violates the fixed status/payload contract. */
        const val INVALID_NATIVE_OUTPUT = -100
        /** Missing, stale or unauthenticated native bridge library. */
        const val BRIDGE_UNAVAILABLE = -101
    }
}

/** Native outcome with operation-specific projections; setup originals never establish monetary completion. */
class KagemushaWalletCallV1 internal constructor(
    @JvmField val status: Int,
    @JvmField val reason: Int,
    @JvmField val platformCode: Int,
    @JvmField val sequenceLow: Long,
    @JvmField val sequenceHigh: Long,
    @JvmField val detail: Int,
    bytes: ByteArray,
) {
    /** Closed support cause, when this status/reason pair is recognized; raw fields are retained. */
    @JvmField val invalidReason: KagemushaWalletInvalidReasonV1? =
        KagemushaWalletInvalidReasonV1.fromNative(status, reason)

    init {
        val carriesBytes = status == REVIEW_EXISTING || status == DEFERRED_COMPLETION || status == EPOCH_PROGRESS || status == DELETION_REVIEW || status == DELETED || status == CREDIT_PROJECTION || status == UNLOAD_CLAIM || status == COMPLETE || status == CREDIT_STATUS || status == SETUP || status == TIME_CHALLENGE || status == ACCOUNT_CHALLENGE || status == ACTIVATION || status == CLOSE_LOADS || status == 31 || status == 33 || status == 36 || status == LEDGER_INSTRUCTION || status == ENROLLMENT_LEDGER_INSTRUCTION || status == LEDGER_CONFIRMED || status == LEDGER_AWAITING || status == LEDGER_REJECTED || status in listOf(18, 19, 23, 24, 25, 27, 28, 37, 38)
        if (status in listOf(41, 42, 43, 44, 45, 49) || (status >= 0 && status !in UNKNOWN..LEDGER_CONFIRMED) || bytes.size > when (status) { DEFERRED_COMPLETION, REVIEW_EXISTING -> 10_062; EPOCH_PROGRESS -> 16; DELETION_REVIEW -> 254; DELETED -> 32; DELETION_REVIEW_DISCARDED, NOT_DELETED -> 0; CREDIT_PROJECTION -> 10_126; ACTIVATION, ENROLLMENT_DISPATCH, CLOSE_LOADS, 36, UNLOAD_CLAIM -> 16_384; LEDGER_INSTRUCTION, ENROLLMENT_LEDGER_INSTRUCTION -> 65_536; 24 -> KagemushaWalletEnrollmentV1.REQUEST_MAX_BYTES; 25 -> 262_144; 28 -> 1024; 37 -> 1028; 38 -> 73_740; 31 -> 21_092; 33, LEDGER_CONFIRMED, LEDGER_AWAITING, LEDGER_REJECTED -> 32; LEDGER_EPOCH_REQUIRED -> 0; else -> 10_034 } ||
            (if (carriesBytes) bytes.isEmpty() else bytes.isNotEmpty()) ||
            ((status == TIME_CHALLENGE || status == ACCOUNT_CHALLENGE) && (bytes.size != 32 || sequenceLow <= 0 || sequenceHigh != 0L)) ||
            (status in listOf(ACTIVATION, CLOSE_LOADS, 31, 32, 34, 35, 36, LEDGER_AWAITING, LEDGER_INSTRUCTION, UNLOAD_CLAIM, COLLECTION_IDLE, DELETED, DELETION_REVIEW_DISCARDED, NOT_DELETED) && (sequenceLow != 0L || sequenceHigh != 0L || detail != 0)) ||
            (status in EXCHANGE_BEGUN..REVIEW_WAITING && (reason != -1 || platformCode != 0)) ||
            (status == EXCHANGE_BEGUN && (sequenceLow <= 0 || sequenceHigh != 0L || detail != 0)) ||
            (status == EXCHANGE_ENDED && (sequenceLow != 0L || sequenceHigh != 0L || detail !in 0..2)) ||
            (status == DEFERRED_NO_WORK && (sequenceLow != 0L || sequenceHigh != 0L || detail != 0)) ||
            (status == DEFERRED_BLOCKED && (sequenceLow != 0L || sequenceHigh != 0L || detail !in 1..6)) ||
            (status == DEFERRED_COMPLETION && (sequenceLow != 0L || sequenceHigh != 0L || detail !in 1..2 || bytes.size < 28)) ||
            (status == REVIEW_EXISTING && (sequenceLow != 0L || sequenceHigh != 0L || detail != 0 || bytes.size < 28)) ||
            (status == REVIEW_WAITING && (sequenceLow != 0L || sequenceHigh != 0L || detail !in listOf(1, 2, 6))) ||
            (status == REVIEW_RETAINED && (sequenceLow <= 0 || sequenceHigh != 0L || detail !in listOf(1, 2, 6))) ||
            (status in COLLECTION_IDLE..COLLECTED && detail != 0) ||
            (status == EPOCH_PROGRESS && (sequenceHigh != 0L || detail != 0 || bytes.size != 16)) ||
            (status == DELETION_REVIEW && (sequenceLow <= 0 || sequenceHigh != 0L || detail != 0 || bytes.size != 254)) ||
            (status == DELETED && (bytes.size != 32 || bytes.all { it == 0.toByte() })) ||
            (status == OPENED && (sequenceLow <= 0 || sequenceHigh != 0L)) ||
            ((status in 18..28 || status in 37..39 || status in ENROLLMENT_LOCAL_ABANDONED..ENROLLMENT_LEDGER_INSTRUCTION) && (sequenceLow <= 0 || sequenceHigh != 0L || detail != 0)) ||
            (status in listOf(LEDGER_CONFIRMED, LEDGER_REJECTED) && java.lang.Long.compareUnsigned(sequenceLow, 2L) < 0) ||
            (status == LEDGER_AWAITING && (bytes.size != 32 || bytes.all { it == 0.toByte() })) ||
            (status == LEDGER_EPOCH_REQUIRED && (sequenceLow == 0L || sequenceHigh != 0L || detail != 0)) ||
            (status in listOf(18, 23) && bytes.size != 32) || (status == 19 && bytes.size != 161) ||
            (status in listOf(33, LEDGER_CONFIRMED, LEDGER_REJECTED) && (sequenceLow == 0L || sequenceHigh != 0L || detail != 0 || bytes.size != 32 || bytes.all { it == 0.toByte() }))) {
            throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
        }
    }
    private val retainedBytes = bytes.copyOf()
    /** Exact canonical bytes returned by Rust; this accessor never assembles or signs again. */
    fun bytes(): ByteArray = retainedBytes.copyOf()
    private fun invalid(): Nothing = throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
    /** Only ordinary operation outcomes can be returned from Bootstrap or Archive. */
    internal fun completion(): KagemushaWalletCallV1 {
        if (status !in UNKNOWN..PREPARING) invalid()
        return this
    }
    /** Setup originals are transport bytes, never a monetary completion. */
    internal fun original(): ByteArray {
        if (status != SETUP || sequenceLow != 0L || sequenceHigh != 0L || detail != 0 || retainedBytes.isEmpty()) invalid()
        return retainedBytes.copyOf()
    }
    internal fun feeClaimInput(beneficiary: ByteArray): KagemushaWalletSetupInputV1 {
        if (status != 31) invalid()
        return KagemushaWalletSetupInputV1(26, first = retainedBytes, second = beneficiary)
    }
    internal fun feeClaimOriginal(): ByteArray {
        if (status != 36) invalid()
        return retainedBytes.copyOf()
    }
    internal fun unloadClaimOriginal(): ByteArray {
        if (status != UNLOAD_CLAIM) invalid()
        return retainedBytes.copyOf()
    }
    internal fun creditedInput(): KagemushaWalletSetupInputV1 {
        require(status == COMPLETE || status == CREDIT_STATUS) { "Receive or CreditStatus required" }
        return KagemushaWalletSetupInputV1(if (status == CREDIT_STATUS) 17 else 16, first = retainedBytes)
    }
    internal fun exchange(owner: Any): KagemushaWalletTimeExchangeV1 {
        if (status != TIME_CHALLENGE || sequenceLow <= 0 || sequenceHigh != 0L || detail != 0 ||
            retainedBytes.size != 32 || retainedBytes.all { it == 0.toByte() }) invalid()
        return KagemushaWalletTimeExchangeV1(owner, sequenceLow, retainedBytes)
    }
    internal fun exchangeToken(): Long {
        if (status != EXCHANGE_BEGUN) invalid()
        return sequenceLow
    }
    internal fun exchangeEnd(): KagemushaWalletExchangeEndV1 {
        if (status != EXCHANGE_ENDED) invalid()
        return KagemushaWalletExchangeEndV1.values()[detail]
    }
    internal fun timeRetained() {
        if (status != TIME_RETAINED || sequenceLow != 0L || sequenceHigh != 0L || detail != 0 || retainedBytes.isNotEmpty()) invalid()
    }
    internal fun idle() {
        if (status != IDLE || sequenceLow != 0L || sequenceHigh != 0L || detail != 0 || retainedBytes.isNotEmpty()) invalid()
    }
    override fun toString(): String = "KagemushaWalletCallV1(status=$status, bytes=[REDACTED])"
    companion object {
        const val EXCHANGE_BEGUN = 60
        const val EXCHANGE_ENDED = 61
        const val DEFERRED_NO_WORK = 62
        const val DEFERRED_BLOCKED = 63
        const val DEFERRED_COMPLETION = 64
        const val REVIEW_RETAINED = 65
        const val REVIEW_EXISTING = 66
        const val REVIEW_WAITING = 67
        const val EPOCH_PROGRESS = 57
        /**
         * Design §3.2 no-marker abandonment: the slot is abandoned locally and there is nothing
         * to submit. It never carries bytes. The marker form is [ENROLLMENT_ABANDONMENT].
         */
        const val ENROLLMENT_LOCAL_ABANDONED = 58
        /** Exact ledger instruction for the enrollment owner's retained signed abandonment. */
        const val ENROLLMENT_LEDGER_INSTRUCTION = 59
        /** DATA from ledger finality ingestion: the original names an unselected epoch; the
         * sequence is the untrusted target height and there are no bytes. */
        const val LEDGER_EPOCH_REQUIRED = 68
        /** Certified rejected execution of one attempt only: height, commit hash. */
        const val LEDGER_REJECTED = 69
        /** Certified successful execution of an Activate or Unload attempt: height, commit hash.
         * Never the walk's retired 44/49, which had this shape with the Iroha header hash: an SDK
         * and a Native from opposite sides of direct finality refuse each other's outcome. */
        const val LEDGER_CONFIRMED = 70
        const val UNKNOWN = 0
        const val COMPLETE = 1
        const val PENDING = 2
        const val NOT_PERFORMED = 3
        const val ARCHIVED = 4
        const val DELIVERY_DATA_LOSS = 5
        const val IDLE = 6
        const val CAUGHT_UP = 7
        const val CHECKPOINT = 8
        const val FOLDED = 9
        const val CREDIT_STATUS = 10
        /** Durable intent exists, but irreversible Advance has not selected it. */
        const val PREPARING = 11
        const val SETUP = 12
        const val TIME_CHALLENGE = 13
        const val TIME_RETAINED = 14
        const val ACCOUNT_CHALLENGE = 15
        const val OPENED = 16
        const val ACTIVATION = 17
        const val ENROLLMENT_READY = 26
        const val ENROLLMENT_DISPATCH = 27
        /** Design §3.2 marker abandonment: the exact retained signed Abandonment frame to submit. */
        const val ENROLLMENT_ABANDONMENT = 28
        const val BACKGROUND_STATUS = 29
        const val CLOSE_LOADS = 30
        const val LEDGER_INSTRUCTION = 40
        /** No retained outcome: the 32-byte entrypoint hash Native derived from the retained wire. */
        const val LEDGER_AWAITING = 46
        const val CREDIT_PROJECTION = 47
        const val UNLOAD_CLAIM = 48
        const val COLLECTION_IDLE = 50
        const val COLLECTION_PROGRESS = 51
        const val COLLECTED = 52
        const val DELETION_REVIEW = 53
        const val DELETED = 54
        const val DELETION_REVIEW_DISCARDED = 55
        const val NOT_DELETED = 56
    }
}

/**
 * One exclusive native wallet owner. Calls may run on workers; activity and payment arrival
 * can preempt folding because this wrapper does not hold a managed lock across a native call.
 * Closing joins cooperative folding and retains every already committed payment in custody.
 *
 * Created only after account admission through an independently provisioned native runtime.
 */
class KagemushaWalletV1 internal constructor(handle: Long) : Closeable, KagemushaWalletCleanupResourceV1 {
    private val owner = AtomicLong(handle)
    internal val deletionGate = KagemushaWalletDeletionGateV1()
    private val closeGate = Any()
    private val retired = java.util.concurrent.atomic.AtomicBoolean(false)
    @Volatile private var closeFailure: Throwable? = null
    /** Cheap authenticated scheduling DATA; no suffix scan or proof work. */
    fun suffixUnloadStatus(): KagemushaWalletSuffixUnloadStatusV1 {
        val reply = suffixReply { KagemushaWalletNativeCallsV1.suffixUnloadStatus(handle()) }
        requireSuffix(reply.status == 77)
        return KagemushaWalletSuffixUnloadStatusV1(reply.bytes())
    }
    /** Exact retained canonical stage; Begin is available before debit only after complete preparation. */
    fun suffixUnloadInstruction(requestId: ByteArray, ordinal: KagemushaWalletUInt128V1): ByteArray {
        val identity = suffixRequestIdentity(requestId)
        val reply = suffixReply { KagemushaWalletNativeCallsV1.suffixUnloadInstruction(handle(), identity, ordinal) }
        requireSuffix(reply.status == 75)
        return reply.bytes()
    }
    /** Read an exact retained signed envelope by bounded index; null means absent, never lost custody. */
    fun suffixUnloadSignedWire(requestId: ByteArray, ordinal: KagemushaWalletUInt128V1, attemptIndex: Long): ByteArray? {
        require(attemptIndex >= 0) { "nonnegative attempt index required" }
        val identity = suffixRequestIdentity(requestId)
        val reply = suffixReply { KagemushaWalletNativeCallsV1.suffixUnloadSignedWire(handle(), identity, ordinal, attemptIndex) }
        requireSuffix(reply.status == 78)
        return reply.bytes().takeIf { it.isNotEmpty() }
    }
    /** Intake binds and retains the exact signed stage before it can leave Native custody. */
    fun suffixUnloadAttemptOutcome(requestId: ByteArray, ordinal: KagemushaWalletUInt128V1,
        signedWire: ByteArray): KagemushaWalletLedgerOutcomeV1 {
        val identity = suffixRequestIdentity(requestId)
        val wire = suffixSignedWire(signedWire)
        return suffixReply { KagemushaWalletNativeCallsV1.suffixUnloadAttemptOutcome(handle(), identity, ordinal, wire) }.ledgerOutcome()
    }

    private fun handle(): Long { deletionGate.requireOrdinary(); return custodyHandle() }
    private fun custodyHandle(): Long {
        closeFailure?.let { throw it }
        check(!retired.get()) { "Native wallet owner is retired" }
        return owner.get().takeIf { it > 0 } ?: throw KagemushaWalletExceptionV1(-2)
    }
    internal fun exchangeHandle(): Long = handle()
    internal fun exchangeCleanupHandle(): Long = custodyHandle()
    /** Register Native's logical exchange synchronously before any UI or worker enqueue. */
    fun beginExchange(): KagemushaWalletExchangeV1 {
        val exactOwner = handle()
        val token = try {
            val reply = KagemushaWalletNativeCallsV1.beginExchange(exactOwner)
                ?: throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
            if (reply.status < 0) throw KagemushaWalletExceptionV1(reply.status, reply.reason, reply.platformCode)
            reply.exchangeToken()
        } catch (failure: Throwable) {
            // An unusable reply may hide an admitted Native exchange. Retire the exact owner
            // instead of leaving an unreachable exchange that permanently blocks maintenance.
            if (failure !is KagemushaWalletExceptionV1 || failure.status == KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT) {
                try { close() } catch (cleanup: Throwable) { if (cleanup !== failure) failure.addSuppressed(cleanup) }
            }
            throw failure
        }
        return KagemushaWalletExchangeV1(this, token) {
            if (cleanupReleased()) KagemushaWalletExchangeEndV1.ALREADY_ENDED
            else {
                val end = KagemushaWalletNativeCallsV1.endExchange(exactOwner, token)
                    ?: throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
                if (end.status < 0) throw KagemushaWalletExceptionV1(end.status, end.reason, end.platformCode)
                end.exchangeEnd()
            }
        }
    }
    /** Retry one source-selected received original; no new Archive is dispatched. */
    fun verifyNextDeferredCredited(): KagemushaWalletCreditProjectionV1? {
        val value = setup(KagemushaWalletSetupInputV1(57))
        return if (value.status == KagemushaWalletCallV1.DEFERRED_NO_WORK) null
            else KagemushaWalletCreditProjectionV1(value).requirePayer()
    }
    /** Attempt one exact queued Archive; Native alone checks current source and idle gates. */
    fun drainDeferredArchive(): KagemushaWalletDeferredArchiveDrainV1 =
        KagemushaWalletDeferredArchiveDrainV1.from(setup(KagemushaWalletSetupInputV1(58)))
    /** Copy exact admitted account/asset originals from the same Native owner. */
    fun metadata(): KagemushaWalletMetadataV1 = KagemushaWalletMetadataV1(observeProjection(0))
    /** Observe a released request without repeating preparation, proving or signing. */
    fun releasedOutputForRequest(requestId: ByteArray): KagemushaWalletReleasedOutputV1 =
        KagemushaWalletReleasedOutputV1(observeProjection(1, requestId))
    /** Read the exact retained output for an already known operation identity. */
    fun releasedOutputForOperation(operationId: ByteArray): KagemushaWalletReleasedOutputV1 =
        KagemushaWalletReleasedOutputV1(observeProjection(2, operationId))
    /** True absence never reserves a replacement Load ordinal or constructs an instruction. */
    fun preparedLedgerLoad(requestId: ByteArray): KagemushaWalletPreparedLoadV1? {
        val retained = requestId.copyOf()
        return KagemushaWalletPreparedLoadV1.observation(observeProjection(3, retained), retained)
    }
    /** Read bounded Native fold/work diagnostics as exact UTF-8 JSON, without advancing custody.
     * Diagnostics confer no readiness, completion or payment authority. Bracket this observation
     * with the caller's monotonic clock before mapping Native's process-local timing fields. */
    fun foldMetricsJSON(): String = KagemushaWalletFoldMetricsV1.decode(observeProjection(4))

    private fun observeProjection(selector: Int, identity: ByteArray = byteArrayOf()): ByteArray {
        val input = identity.copyOf()
        require(selector in 0..4 && if (selector == 0 || selector == 4) input.isEmpty() else input.size == 32 && input.any { it != 0.toByte() })
        val owner = handle() // same close/deletion fence as every ordinary owner operation
        val result = try { KagemushaWalletNativeWorkerV1.shared.run { KagemushaWalletObservationNativeV1.observe(owner, selector, input) } }
            catch (_: LinkageError) { throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.BRIDGE_UNAVAILABLE) }
            ?: throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
        return result.original(intArrayOf(5268, 20_134, 20_134, 65_756,
            KagemushaWalletFoldMetricsV1.MAX_ORIGINAL_BYTES)[selector])
    }
    private fun call(operation: Int, first: ByteArray = byteArrayOf(), second: ByteArray = byteArrayOf()): KagemushaWalletCallV1 {
        val value = KagemushaWalletNativeCallsV1.call(handle(), operation, first.copyOf(), second.copyOf())
            ?: throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
        if (value.status < 0) throw KagemushaWalletExceptionV1(value.status, value.reason, value.platformCode)
        return value.completion()
    }
    internal fun setup(input: KagemushaWalletSetupInputV1, exchangeId: Long = 0): KagemushaWalletCallV1 {
        val value = KagemushaWalletNativeCallsV1.setup(handle(), exchangeId, input.identity(), input.selector,
            input.amount.low, input.amount.high, input.token, input.first(), input.second(), input.third())
            ?: throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
        if (value.status < 0) throw KagemushaWalletExceptionV1(value.status, value.reason, value.platformCode)
        return value
    }
    /** Recover the retained owner’s attempted deletion; restart cleanup belongs to native custody reconciliation. */
    fun resumeCustodyDeletion(): KagemushaWalletDeletionStatusV1 =
        deletionGate.resume { deletionSetup(KagemushaWalletSetupInputV1(50)) }
    internal fun deletionSetup(input: KagemushaWalletSetupInputV1, exchangeId: Long = 0): KagemushaWalletCallV1 {
        val value = KagemushaWalletNativeCallsV1.setup(custodyHandle(), exchangeId, input.identity(), input.selector,
            input.amount.low, input.amount.high, input.token, input.first(), input.second(), input.third())
            ?: throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
        if (value.status < 0) throw KagemushaWalletExceptionV1(value.status, value.reason, value.platformCode)
        return value
    }
    /** Canonical instruction framing; ledger execution still validates every authority. */
    fun ledgerInstruction(kind: KagemushaWalletLedgerTransportV1, original: ByteArray): ByteArray {
        val result = setup(KagemushaWalletSetupInputV1(29, token = kind.tag, first = original))
        if (result.status != KagemushaWalletCallV1.LEDGER_INSTRUCTION) throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
        return result.bytes()
    }
    /** The outcome of this exact signed Unload envelope over this exact claim, or Awaiting with
     * the entrypoint Native derived. Only Confirmed establishes the payout; Rejected closes this
     * envelope only. Reads never verify or write. */
    fun unloadAttemptOutcome(claim: ByteArray, signedWire: ByteArray): KagemushaWalletLedgerOutcomeV1 =
        KagemushaWalletLedgerOutcomeV1.of(setup(KagemushaWalletSetupInputV1(33, first = claim, second = signedWire)))
    /** This retained attempt's outcome: the wallet's activation, this attempt's authenticated
     * rejection, or Awaiting with Native's route selector. Reads never verify or write. */
    fun activationAttemptOutcome(signedWire: ByteArray): KagemushaWalletLedgerOutcomeV1 =
        KagemushaWalletLedgerOutcomeV1.of(setup(KagemushaWalletSetupInputV1(37, first = signedWire)))
    /** Canonical ledger claim for a completed Unload request, never settlement confirmation.
     * Native selects the admitted account and exact retained package/quote. A charged Unload
     * requires the quote's canonical beneficiary; uncharged Unload requires absence. */
    @JvmOverloads
    fun unloadClaimTransport(requestId: ByteArray, chargeBeneficiary: ByteArray? = null): ByteArray {
        require(chargeBeneficiary == null || chargeBeneficiary.isNotEmpty()) { "charge beneficiary original" }
        return setup(KagemushaWalletSetupInputV1(45, identity = requestId,
            first = chargeBeneficiary ?: ByteArray(0))).unloadClaimOriginal()
    }
    /** One bounded native collection turn. No foreign path or acknowledgement is accepted.
     * Keys, permanent replay records and required fee/activation originals remain retained.
     * Repeat the same sequence after interruption until Collected. */
    fun collectRetainedStep(sequence: KagemushaWalletUInt128V1): KagemushaWalletCollectionStatusV1 =
        KagemushaWalletCollectionStatusV1.from(setup(KagemushaWalletSetupInputV1(47, amount = sequence)), sequence)

    /** Read both exact originals from one native-retained fee claim; null means no pending claim. */
    fun feeClaim(creditId: ByteArray): KagemushaWalletFeeClaimV1? {
        val result = setup(KagemushaWalletSetupInputV1(20, identity = creditId))
        if (result.status == 32) return null
        if (result.status != 31) throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
        val original = result.bytes()
        return KagemushaWalletFeeClaimV1(
            setup(KagemushaWalletSetupInputV1(21, first = original)).original(),
            setup(KagemushaWalletSetupInputV1(22, first = original)).original(),
        )
    }
    /** Canonical ledger FeeClaim; beneficiary is an original AccountId checked by Native
     * against the retained schedule. Null means no pending retained claim. */
    fun feeClaimTransport(creditId: ByteArray, beneficiary: ByteArray): ByteArray? {
        val retained = setup(KagemushaWalletSetupInputV1(20, identity = creditId))
        if (retained.status == 32) return null
        return setup(retained.feeClaimInput(beneficiary)).feeClaimOriginal()
    }
    /** Convert an already held Payment and completed Request for the historical beneficiary.
     * Native checks their exact bindings. This reads no retained fee claim and submits nothing. */
    fun heldFeeClaimTransport(payment: ByteArray, request: ByteArray, beneficiary: ByteArray): ByteArray =
        setup(KagemushaWalletSetupInputV1(60, first = payment, second = request, third = beneficiary)).feeClaimOriginal()

    /** Protected native Load epoch, retaining older committees for delayed receipts. */
    fun epochProgress(): KagemushaWalletEpochProgressV1 =
        KagemushaWalletEpochProgressV1(setup(KagemushaWalletSetupInputV1(52)))
    /** Selected native progress, or null before any checkpoint has been selected. */
    fun ledgerProgress(): KagemushaWalletLedgerProgressV1? {
        val result = setup(KagemushaWalletSetupInputV1(24))
        return if (result.status == 34) null else KagemushaWalletLedgerProgressV1(result)
    }
    /** Native-selected asset and fee digest for local original lookup; no operation authority. */
    fun requestFeeSelection(): KagemushaWalletRequestFeeSelectionV1 =
        KagemushaWalletRequestFeeSelectionV1(setup(KagemushaWalletSetupInputV1(38)))
    /** Authenticate two full PolicyData envelopes against the currently selected fee policy. */
    fun validateRequestFeePolicy(scheduleEnvelope: ByteArray, certificatesEnvelope: ByteArray): KagemushaWalletRequestFeeSelectionV1 =
        KagemushaWalletRequestFeeSelectionV1(setup(KagemushaWalletSetupInputV1(40,
            first = scheduleEnvelope, second = certificatesEnvelope)))
    /** The payer companion of this wallet's own [payment] (its exact Payment original): canonical
     * `KagemushaWalletPayerCompanionV1` bytes of the retained Send's historical credential and exact
     * issuer certificate set. Native verifies exact Payment ownership against that Send's durable
     * custody, so recovery also works after credential renewal. Carry it beside the Payment
     * (`IrohaPeerWalletPaymentV1`) and retain both for exact-byte retries; it grants no authority. */
    fun paymentCompanion(payment: ByteArray): ByteArray =
        setup(KagemushaWalletSetupInputV1(55, first = payment)).original()
    /** Convert durable Receive/Status bytes to canonical peer evidence, without granting a proof verdict. */
    fun credited(received: KagemushaWalletCallV1): ByteArray {
        return setup(received.creditedInput()).original()
    }
    /** Read exact bound Archive completion, including after original Send witness collection. */
    fun creditedStatusForSend(sendRequestId: ByteArray, original: ByteArray): KagemushaWalletCallV1 =
        setup(KagemushaWalletSetupInputV1(42, identity = sendRequestId, first = original)).completion()
    /** Observe one exact durable Receive, using fresh covering evidence before or after collection. */
    fun receivedCredit(receiveRequestId: ByteArray): KagemushaWalletCreditProjectionV1 =
        KagemushaWalletCreditProjectionV1(setup(KagemushaWalletSetupInputV1(43, identity = receiveRequestId))).requireReceiver()
    /** Observe only the exact retained Archive anchor; new receipts use exchange intake. */
    fun deliveredCredit(sendRequestId: ByteArray, anchor: ByteArray): KagemushaWalletCreditProjectionV1 =
        KagemushaWalletCreditProjectionV1(setup(KagemushaWalletSetupInputV1(44,
            identity = sendRequestId, first = anchor))).requirePayer()
    /** Frame exact original bytes for peer transport, without monetary admission. */
    fun envelope(kind: KagemushaWalletTransportKindV1, original: ByteArray): ByteArray =
        setup(KagemushaWalletSetupInputV1(6 + kind.tag, first = original)).original()
    /** Extract an expected original kind under this native wallet's scheme, without accepting value. */
    fun original(kind: KagemushaWalletTransportKindV1, envelope: ByteArray): ByteArray =
        setup(KagemushaWalletSetupInputV1(10 + kind.tag, first = envelope)).original()
    /** Resolve the local request identity, including distinct Preparing and irreversible Pending. */
    fun requestStatus(requestId: ByteArray): KagemushaWalletCallV1 {
        word(requestId); require(requestId.any { it != 0.toByte() }); return call(5, requestId)
    }
    /** Retrieve exact retained bytes; unknown, pending and delivery loss remain distinct. */
    fun retry(operationId: ByteArray): KagemushaWalletCallV1 { word(operationId); return call(1, operationId) }
    /** Reconcile and finish the selected operation without a second debit. */
    fun resume(): KagemushaWalletCallV1 = call(2)
    /** Observe the native worker without waiting for its proof or preempting it.
     * A retained failure is thrown; later activity/payment can resume after observation. */
    fun foldStatus(): KagemushaWalletBackgroundStatusV1 =
        KagemushaWalletBackgroundStatusV1(setup(KagemushaWalletSetupInputV1(18)))
    /** Compute at most one checkpoint. Run off the UI thread; activity enables background work. */
    fun foldOnce(): KagemushaWalletCallV1 = call(3)
    /** Native ownership and proof backlog, without operation readiness. Call on a worker. */
    fun snapshot(): KagemushaWalletSnapshotV1 {
        val reply = KagemushaWalletNativeCallsV1.snapshot(handle()) ?: throw KagemushaWalletExceptionV1(KagemushaWalletExceptionV1.INVALID_NATIVE_OUTPUT)
        if (reply.status < 0) throw KagemushaWalletExceptionV1(reply.status, reply.reason, reply.platformCode)
        return KagemushaWalletSnapshotV1(reply)
    }
    /** Canonical CreditStatus for the immutable first Payment identity. */
    fun creditStatus(creditId: ByteArray, paymentDigest: ByteArray): KagemushaWalletCallV1 {
        word(creditId); word(paymentDigest); return call(4, creditId, paymentDigest)
    }
    /** Foreground or charging enables folding; leaving both cancels at a cooperative boundary. */
    fun setActivity(foreground: Boolean, charging: Boolean) {
        checked(KagemushaWalletNativeCallsV1.activity(handle(), if (foreground) 1 else 0, if (charging) 1 else 0))
    }
    /** Release exclusive native custody. Never deletes key material, markers or retained bytes. */
    override fun close() = synchronized(closeGate) { closeFailure?.let{throw it}; closeAttempt() }
    /** Explicit retry retains the same Native ID and permanently fences every operation. */
    override fun retryCleanup() = synchronized(closeGate) { closeAttempt() }
    override fun cleanupReleased():Boolean = owner.get()==0L
    private fun closeAttempt() {
        retired.set(true)
        val handle=owner.get()
        if(handle>0) {
            try{checked(KagemushaWalletNativeCallsV1.close(handle));owner.set(0);closeFailure=null}
            catch(failure:Throwable){
                closeFailure=failure
                KagemushaWalletInstalledRuntimeV1.retainFailure(this,failure)
                throw failure
            }
        }
    }

    override fun toString(): String = "KagemushaWalletV1(owner=[REDACTED])"
    companion object {
        private fun word(bytes: ByteArray) { require(bytes.size == 32) { "identity must be exactly32 bytes" } }
        private fun checked(status: Int) { if (status != 0) throw KagemushaWalletExceptionV1(status) }

    }
}

/** JNI declarations share the current authenticated native library loader. */
internal object KagemushaWalletNativeV1 {
    @JvmStatic external fun revision(): Int
    /** Native intake ceilings in bytes, epoch certificate in the high u32 and ledger finality in the low u32. */
    @JvmStatic external fun finalityBounds(): Long
    /** [accountPublicKey] is the account's 32-byte Ed25519 key; Native checks it against [account]. */
    @JvmStatic external fun openBeginWithAccountKey(runtime: Long, credential: ByteArray, certificates: ByteArray, account: ByteArray, accountPublicKey: ByteArray, asset: ByteArray): KagemushaWalletCallV1?
    /** Native refuses a key other than the one begin retained before verifying [signature]. */
    @JvmStatic external fun openFinishWithAccountKey(runtime: Long, accountPublicKey: ByteArray, signature: ByteArray): KagemushaWalletCallV1?
    @JvmStatic external fun openCancel(runtime: Long): Int
    @JvmStatic external fun close(handle: Long): Int
    @JvmStatic external fun beginExchange(handle: Long): KagemushaWalletCallV1?
    @JvmStatic external fun endExchange(handle: Long, exchangeId: Long): KagemushaWalletCallV1?
    @JvmStatic external fun activity(handle: Long, foreground: Int, charging: Int): Int
    @JvmStatic external fun call(handle: Long, operation: Int, first: ByteArray, second: ByteArray): KagemushaWalletCallV1?
    /** [accountPublicKey] is exactly 32 bytes for selectors 0, 1, 5, 8 and 12 and empty otherwise. */
    @JvmStatic external fun enrollmentWithAccountKey(runtime: Long, selector: Int, first: ByteArray, second: ByteArray, accountPublicKey: ByteArray, third: ByteArray, certificates: Array<ByteArray>): KagemushaWalletCallV1?
    /** Native closed E1 refusal table: holder class 1 Phone, 2 App, 3 Attempt, 4 Account, or -1. */
    @JvmStatic external fun enrollmentRefusal(code: Int, android: Boolean): Int
    @JvmStatic external fun setup(handle: Long, exchangeId: Long, setupId: ByteArray, selector: Int, amountLow: Long, amountHigh: Long, token: Long, first: ByteArray, second: ByteArray, third: ByteArray): KagemushaWalletCallV1?
    @JvmStatic external fun execute(handle: Long, exchangeId: Long, requestId: ByteArray, selector: Int, amountLow: Long, amountHigh: Long, first: ByteArray, second: ByteArray, third: ByteArray): KagemushaWalletCallV1?
    @JvmStatic external fun snapshot(handle: Long): KagemushaWalletSnapshotReplyV1?
    @JvmStatic external fun review(handle: Long, exchangeId: Long, requestId: ByteArray, selector: Int, amountLow: Long, amountHigh: Long, expectation: Int, expectedProjection: ByteArray, first: ByteArray, second: ByteArray): KagemushaWalletReviewReplyV1?
    @JvmStatic external fun suffixUnloadStatus(handle: Long): KagemushaWalletSuffixUnloadReplyV1?
    @JvmStatic external fun suffixUnloadPrepare(handle: Long, exchangeId: Long, requestId: ByteArray, amountLow: Long, amountHigh: Long, quote: ByteArray, certificates: ByteArray, beneficiary: ByteArray): KagemushaWalletSuffixUnloadReplyV1?
    @JvmStatic external fun suffixUnloadResume(handle: Long, exchangeId: Long, requestId: ByteArray): KagemushaWalletSuffixUnloadReplyV1?
    @JvmStatic external fun executeReviewedSuffixUnload(handle: Long, exchangeId: Long, token: Long): KagemushaWalletSuffixUnloadReplyV1?
    @JvmStatic external fun suffixUnloadInstruction(handle: Long, requestId: ByteArray, ordinalLow: Long, ordinalHigh: Long): KagemushaWalletSuffixUnloadReplyV1?
    @JvmStatic external fun suffixUnloadAttemptOutcome(handle: Long, requestId: ByteArray, ordinalLow: Long, ordinalHigh: Long, signedWire: ByteArray): KagemushaWalletSuffixUnloadReplyV1?
    @JvmStatic external fun suffixUnloadIngestFinality(handle: Long, exchangeId: Long, requestId: ByteArray, ordinalLow: Long, ordinalHigh: Long, signedWire: ByteArray, finality: ByteArray): KagemushaWalletSuffixUnloadReplyV1?
    @JvmStatic external fun suffixUnloadSignedWire(handle: Long, requestId: ByteArray, ordinalLow: Long, ordinalHigh: Long, attemptIndex: Long): KagemushaWalletSuffixUnloadReplyV1?

    @JvmStatic external fun executeReviewed(handle: Long, exchangeId: Long, token: Long): KagemushaWalletCallV1?
    @JvmStatic external fun discardReview(handle: Long, exchangeId: Long, token: Long): Int
}

/** Existing signed policy classes; these selectors never choose proof keys or state roots. */
enum class KagemushaWalletRefreshKindV1(internal val selector: Int) {
    CREDENTIAL(3), SCHEME_POLICY(4), TIME_ANCHOR(6), QUOTA_SHARE(7),
}

/** Allocation-bounded copies for the fixed JNI request. Validation is not monetary admission. */
internal class KagemushaWalletOperationInputV1(
    requestId: ByteArray,
    val selector: Int,
    val amount: KagemushaWalletUInt128V1 = KagemushaWalletUInt128V1(0, 0),
    first: ByteArray = byteArrayOf(), second: ByteArray = byteArrayOf(), third: ByteArray = byteArrayOf(),
) {
    private val identity: ByteArray
    private val originals: List<ByteArray>
    init {
        val limits = when (selector) {
            0 -> intArrayOf(512, ToriiKagemushaWalletLoadSelectionV1.FINALITY_MAXIMUM_BYTES, 0)
            2 -> intArrayOf(10_034, 1_024, 10_034)
            3, 4 -> intArrayOf(1_024, 10_034, 0)
            5 -> intArrayOf(65_536 * 34 + 512, 10_034, 0)
            6 -> intArrayOf(512, 10_034, 0)
            7 -> intArrayOf(8_192, 10_034, 0)
            9 -> intArrayOf(0, 0, 0)
            10 -> intArrayOf(10_034, 2_048, 0)
            else -> throw IllegalArgumentException("unknown lifecycle operation")
        }
        require(requestId.size == 32 && requestId.any { it != 0.toByte() } != (selector == 5)) {
            "request identity must be exactly 32 bytes, nonzero except for the local list install"
        }
        val nonzero = amount.low != 0L || amount.high != 0L
        require(!nonzero) { "ordinary operations have no caller amount" }
        val inputs = listOf(first, second, third)
        for (index in inputs.indices) {
            require(inputs[index].size <= limits[index]) { "original exceeds operation bound" }
            if ((selector < 8 || selector == 10) && limits[index] != 0) require(inputs[index].isNotEmpty()) { "required original is empty" }
        }
        identity = requestId.copyOf()
        originals = inputs.map { it.copyOf() }
    }
    fun requestId(): ByteArray = identity.copyOf()
    fun first(): ByteArray = originals[0].copyOf()
    fun second(): ByteArray = originals[1].copyOf()
    fun third(): ByteArray = originals[2].copyOf()
    override fun toString(): String = "KagemushaWalletOperationInputV1(originals=[REDACTED])"
}
