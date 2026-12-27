package org.hyperledger.iroha.sdk.client

import java.nio.charset.StandardCharsets
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.Test

/** Injected adapter controls only; these do not verify a native settlement. */
class NativePaymentTests {
    private fun config() = NativePaymentSessionConfiguration(NetworkId.fromBytes(ByteArray(32) { 1 }),
        "payments", "authority", 753, "https://bank.example", "ed25519", "/pending", "/checkpoints")
    private fun session(backend: PaymentTestBackend, executor: Executor = Executor { it.run() }) =
        NativePaymentSession.openWithBackend(config(), byteArrayOf(1), byteArrayOf(2), byteArrayOf(3), byteArrayOf(4), ByteArray(32) { 5 }, executor, backend)
    private fun operation(backend: PaymentTestBackend, executor: Executor = Executor { it.run() }): NativePaymentOperation =
        session(backend, executor).use { it.payment(byteArrayOf(5), byteArrayOf(6)) }

    @Test fun originalsAreSnapshottedAndSecretsClearedAfterSynchronousBinding() {
        val backend = PaymentTestBackend()
        val key = byteArrayOf(3); val token = byteArrayOf(4)
        val finalityKey = ByteArray(32) { 5 }
        val session = NativePaymentSession.openWithBackend(config(), byteArrayOf(1), byteArrayOf(2), key, token, finalityKey, Executor { it.run() }, backend)
        assertArrayEquals(byteArrayOf(3), key); assertArrayEquals(byteArrayOf(4), token)
        assertArrayEquals(byteArrayOf(3), backend.observed["key"])
        assertArrayEquals(ByteArray(32) { 5 }, finalityKey)
        assertArrayEquals(finalityKey, backend.observed["finalityKey"])
        assertFalse(String(requireNotNull(backend.observed["config"]), StandardCharsets.UTF_8).contains("finality_key"))
        assertTrue(backend.borrowed.values.all { bytes -> bytes.all { it == 0.toByte() } })
        val intent = byteArrayOf(5); val fees = byteArrayOf(6)
        val operation = session.payment(intent, fees)
        intent[0] = 9; fees[0] = 9
        assertArrayEquals(byteArrayOf(5), backend.observed["intent"])
        assertArrayEquals(byteArrayOf(6), backend.observed["fees"])
        assertEquals("a".repeat(64), operation.id())
        session.close(); session.close(); operation.close(); operation.close()
        assertEquals(1, backend.closed(PaymentOwnerKind.SESSION)); assertEquals(1, backend.closed(PaymentOwnerKind.OPERATION))
        assertThrows(NativePaymentException::class.java) { session.payment(byteArrayOf(1), byteArrayOf(2)) }
        assertThrows(IllegalArgumentException::class.java) { NativePaymentRunOptions(maxFinalityProofReads = 0) }
    }

    @Test fun invalidFinalityKeysAreRefusedBeforeOpeningSession() {
        val backend = PaymentTestBackend()
        for (key in listOf(ByteArray(0), ByteArray(31) { 4 }, ByteArray(32), ByteArray(33) { 4 })) {
            assertThrows(IllegalArgumentException::class.java) {
                NativePaymentSession.openWithBackend(
                    config(), byteArrayOf(1), byteArrayOf(2), byteArrayOf(3), byteArrayOf(),
                    key, Executor { it.run() }, backend,
                )
            }
        }
        assertTrue(backend.observed.isEmpty())
    }

    @Test fun runOptionsSerializeRustDefaultsAndExplicitOverrides() {
        val backend = PaymentTestBackend()
        operation(backend).use { payment ->
            fun submitted(options: NativePaymentRunOptions): Any? {
                payment.submit(options).get().close()
                return JsonParser.parse(String(requireNotNull(backend.observed["options"]), StandardCharsets.UTF_8))
            }
            assertEquals(
                mapOf(
                    "observation_timeout_ms" to 30_000L,
                    "poll_interval_ms" to 500L,
                    "max_finality_proof_reads" to 64L,
                    "retransmit_identical_bytes" to false,
                    "retry_rejected_step" to false,
                ),
                submitted(NativePaymentRunOptions()),
            )
            assertEquals(
                mapOf(
                    "observation_timeout_ms" to 400L,
                    "poll_interval_ms" to 10L,
                    "max_finality_proof_reads" to 3L,
                    "retransmit_identical_bytes" to true,
                    "retry_rejected_step" to true,
                ),
                submitted(NativePaymentRunOptions(400, 10, 3, retransmitIdenticalBytes = true, retryRejectedStep = true)),
            )
        }
    }

    @Test fun submitResumeRecoverDelegateOnceWithExactRunOptionsAndReadOnlyRecovery() {
        val backend = PaymentTestBackend(); val operation = operation(backend)
        val options = NativePaymentRunOptions(400, 10, 3)
        operation.submit(options).get().close(); operation.resume(options).get().close(); operation.recover(options).get().close()
        assertEquals(listOf(PaymentAction.SUBMIT, PaymentAction.RESUME, PaymentAction.RECOVER), backend.actions)
        assertEquals(3, backend.closed(PaymentOwnerKind.CALL)); assertEquals(3, backend.closed(PaymentOwnerKind.OUTCOME))
        val wire = String(requireNotNull(backend.observed["options"]), StandardCharsets.UTF_8)
        assertTrue(wire.contains("\"max_finality_proof_reads\":3")); assertTrue(wire.contains("\"observation_timeout_ms\":400"))
        assertThrows(IllegalArgumentException::class.java) { operation.resume(NativePaymentRunOptions(retryRejectedStep = true)) }
        assertThrows(IllegalArgumentException::class.java) { operation.recover(NativePaymentRunOptions(retransmitIdenticalBytes = true)) }
        assertEquals(3, backend.actions.size)
    }

    @Test fun cancellationSignalsNativeBeforeDependentCallbacksCanRunAQueuedPayment() {
        val backend = PaymentTestBackend()
        lateinit var queued: Runnable
        operation(backend, Executor { queued = it }).use { payment ->
            val future = payment.submit(NativePaymentRunOptions())
            var signalsAtWait = -1
            future.whenComplete { _, _ ->
                // A direct continuation can drain the executor inside cancel().
                signalsAtWait = backend.cancelCount
                queued.run()
            }
            assertTrue(future.cancel(false))
            assertTrue(future.isCancelled)
            assertEquals(1, signalsAtWait)
            assertEquals(1, backend.closed(PaymentOwnerKind.CALL))
            assertEquals(1, backend.closed(PaymentOwnerKind.OUTCOME))
        }
    }

    @Test fun repeatedCancellationSignalsOnceAndLeavesCompletedRecoveryAlone() {
        val backend = PaymentTestBackend()
        lateinit var queued: Runnable
        operation(backend, Executor { queued = it }).use { payment ->
            val cancelled = payment.resume(NativePaymentRunOptions())
            assertTrue(cancelled.cancel(false))
            assertTrue(cancelled.cancel(true))
            assertEquals(1, backend.cancelCount)
            queued.run()
            val recovered = payment.recover(NativePaymentRunOptions())
            queued.run()
            assertFalse(recovered.cancel(false))
            recovered.get().use { assertNotNull(it.infoJson()) }
            assertEquals(1, backend.cancelCount)
            assertEquals(2, backend.closed(PaymentOwnerKind.CALL))
            assertEquals(2, backend.closed(PaymentOwnerKind.OUTCOME))
        }
    }

    @Test fun cancelledFutureAndParentCloseRetainAcceptedNativeCallUntilWorkerReturns() {
        val backend = PaymentTestBackend(); backend.entered = CountDownLatch(1); backend.release = CountDownLatch(1)
        val executor = Executors.newSingleThreadExecutor()
        try {
            val session = session(backend, executor); val operation = session.payment(byteArrayOf(1), byteArrayOf(2))
            val future = operation.submit(NativePaymentRunOptions())
            assertTrue(backend.entered!!.await(5, TimeUnit.SECONDS))
            session.close(); operation.close(); assertTrue(future.cancel(true))
            assertEquals(1, backend.cancelCount); assertTrue(future.isCancelled)
            assertEquals(0, backend.closed(PaymentOwnerKind.CALL)); assertEquals(0, backend.closed(PaymentOwnerKind.OUTCOME))
            backend.release!!.countDown()
            executor.shutdown(); assertTrue(executor.awaitTermination(5, TimeUnit.SECONDS))
            assertEquals(1, backend.closed(PaymentOwnerKind.CALL)); assertEquals(1, backend.closed(PaymentOwnerKind.OUTCOME))
        } finally { backend.release!!.countDown(); executor.shutdown(); executor.awaitTermination(5, TimeUnit.SECONDS) }
    }

    @Test fun rejectedExecutorAndFailedWaitCloseOriginalCallAndFutureCannotBeForged() {
        val backend = PaymentTestBackend()
        val refused = operation(backend, Executor { throw RejectedExecutionException("test") }).submit(NativePaymentRunOptions())
        assertTrue(refused.isCompletedExceptionally); assertEquals(1, backend.closed(PaymentOwnerKind.CALL))
        backend.waitFailure = true
        val failed = operation(backend).submit(NativePaymentRunOptions())
        assertTrue(failed.isCompletedExceptionally); assertEquals(2, backend.closed(PaymentOwnerKind.CALL))
        backend.waitFailure = false
        val result = operation(backend).recover(NativePaymentRunOptions())
        val outcome = result.get()
        assertFalse(result.complete(outcome)); assertFalse(result.completeExceptionally(IllegalStateException("test")))
        assertThrows(UnsupportedOperationException::class.java) { result.obtrudeValue(outcome) }
        assertThrows(UnsupportedOperationException::class.java) { result.obtrudeException(IllegalStateException("test")) }
        outcome.close()
    }

    @Test fun onlyOriginalReceiptHandleCanReachSameBindingInboxAndCopiedProjectionsStayInformational() {
        val backend = PaymentTestBackend(); val operation = operation(backend)
        val rejected = operation.submit(NativePaymentRunOptions()).get()
        assertTrue(String(rejected.infoJson(), StandardCharsets.UTF_8).contains("true"))
        assertNull(rejected.receipt(), "informational has_receipt cannot create authority"); rejected.close()
        backend.hasReceipt = true
        val settled = operation.recover(NativePaymentRunOptions()).get(); val receipt = requireNotNull(settled.receipt()); settled.close()
        val evidence = receipt.executionEvidence(); evidence[0] = 0
        assertArrayEquals(byteArrayOf(9), receipt.executionEvidence())
        assertEquals("hash", receipt.transactionHash()); assertArrayEquals("{}".toByteArray(), receipt.settlementJson()); assertArrayEquals("{}".toByteArray(), receipt.feesJson())
        val inbox = NativePaymentInbox.openWithBackend("/inbox", 8192, 753, backend)
        assertEquals(NativePaymentCreditStatus.RECORDED, inbox.credit(receipt, "customer", "asset"))
        backend.creditStatus = 1
        assertEquals(NativePaymentCreditStatus.ALREADY_RECORDED_NOTIFICATION_PENDING, inbox.credit(receipt, "customer", "asset"))
        assertArrayEquals(byteArrayOf(8), inbox.pendingNotification(receipt, "customer", "asset"))
        inbox.acknowledge(receipt, "customer", "asset"); backend.creditStatus = 2; backend.hasNotification = false
        assertEquals(NativePaymentCreditStatus.ALREADY_RECORDED_ACKNOWLEDGED, inbox.credit(receipt, "customer", "asset")); assertNull(inbox.pendingNotification(receipt, "customer", "asset"))
        val foreign = NativePaymentInbox.openWithBackend("/other", 8192, 753, PaymentTestBackend())
        assertThrows(IllegalArgumentException::class.java) { foreign.credit(receipt, "customer", "asset") }
        assertEquals(listOf("customer", "asset"), backend.mapping)
        receipt.close(); assertThrows(NativePaymentException::class.java) { inbox.credit(receipt, "customer", "asset") }
    }

    @Test fun fullReturnDelegatesExactUnsignedExpiryAndRequiresOpaqueLinkedOwner() {
        val backend = PaymentTestBackend(); backend.hasReceipt = true
        val session = session(backend); val payment = session.payment(byteArrayOf(1), byteArrayOf(2))
        assertNull(payment.returnTermsJson())
        val paid = payment.submit(NativePaymentRunOptions()).get(); val original = requireNotNull(paid.receipt()); paid.close()
        val fees = "{\"return_fee\":7}".toByteArray()
        val returned = session.fullReturn(original, "18446744073709551615", fees)
        assertArrayEquals("18446744073709551615".toByteArray(), backend.observed["returnExpiry"])
        assertArrayEquals(fees, backend.observed["returnFees"])
        assertTrue(backend.borrowed["returnExpiry"]!!.all { it == 0.toByte() })
        assertTrue(backend.borrowed["returnFees"]!!.all { it == 0.toByte() })
        assertNotNull(returned.returnTermsJson())
        val outcome = returned.submit(NativePaymentRunOptions()).get()
        assertNull(outcome.linkedReturn(), "informational JSON cannot supply a native owner")
        backend.hasLink = true; val linked = requireNotNull(outcome.linkedReturn()); outcome.close(); returned.close()
        val linkedOriginal = linked.original(); val reverse = linked.reverse()
        assertEquals(listOf(true, false), backend.linkSelections)
        assertArrayEquals("{\"original_network\":\"native\"}".toByteArray(), linked.linkJson())
        val verified = NativePaymentVerifiedReturn.verify(original, reverse, "18446744073709551615", fees)
        assertArrayEquals("18446744073709551615".toByteArray(), backend.observed["verifyReturnExpiry"])
        assertArrayEquals(fees, backend.observed["verifyReturnFees"])
        assertTrue(backend.borrowed["verifyReturnFees"]!!.all { it == 0.toByte() })
        linked.close(); linked.close(); verified.close()
        assertEquals(2, backend.closed(PaymentOwnerKind.LINKED_RETURN))
        assertEquals("hash", original.transactionHash(), "original success remains usable")
        assertEquals("hash", linkedOriginal.transactionHash(), "child outlives its linked parent")
        assertThrows(NativePaymentException::class.java) { linked.original() }
        original.close(); linkedOriginal.close(); reverse.close(); session.close(); payment.close()
    }

    @Test fun linkedReturnRefusesForeignBindingMissingOwnerAndPreservesNativeRefusal() {
        val backend = PaymentTestBackend(); backend.hasReceipt = true
        val operation = operation(backend); val outcome = operation.submit(NativePaymentRunOptions()).get()
        val original = requireNotNull(outcome.receipt())
        val foreignBackend = PaymentTestBackend(); foreignBackend.hasReceipt = true
        val foreignOperation = operation(foreignBackend); val foreignOutcome = foreignOperation.submit(NativePaymentRunOptions()).get()
        val foreign = requireNotNull(foreignOutcome.receipt())
        assertThrows(IllegalArgumentException::class.java) { session(backend).fullReturn(foreign, "12", byteArrayOf(1)) }
        assertThrows(IllegalArgumentException::class.java) { NativePaymentVerifiedReturn.verify(original, foreign, "12", byteArrayOf(1)) }
        assertThrows(IllegalArgumentException::class.java) { session(backend).fullReturn(original, "1".repeat(21), byteArrayOf(1)) }
        backend.returnFailure = true
        val refusal = assertThrows(NativePaymentException::class.java) {
            // Same-owner input must reach the native validator without a lock cycle.
            NativePaymentVerifiedReturn.verify(original, original, "01", byteArrayOf(1))
        }
        assertEquals(-1, refusal.code)
        assertArrayEquals("01".toByteArray(), backend.observed["verifyReturnExpiry"])
        backend.returnFailure = false; backend.hasLink = true; backend.missingLinkedReceipt = true
        val linked = requireNotNull(outcome.linkedReturn())
        assertThrows(NativePaymentException::class.java) { linked.reverse() }
        original.close()
        assertThrows(NativePaymentException::class.java) { session(backend).fullReturn(original, "12", byteArrayOf(1)) }
        linked.close(); foreign.close(); outcome.close(); foreignOutcome.close(); operation.close(); foreignOperation.close()
    }

    @Test fun receiverPreservesIndependentInputsAndHasNoLifetimeReadCounter() {
        val backend = PaymentTestBackend()
        val receiver = NativePaymentReceiver.openWithBackend(byteArrayOf(1), byteArrayOf(2), byteArrayOf(3), "expected", 8192, 753, backend)
        repeat(65) { receiver.verifyNext(byteArrayOf(it.toByte())).close() }
        receiver.verifyReceipt(byteArrayOf(9)).close()
        assertEquals(List(65) { false } + true, backend.verifications)
        assertArrayEquals(byteArrayOf(2), backend.observed["receiverPins"])
        assertArrayEquals(byteArrayOf(3), backend.observed["receiverIntent"])
        assertThrows(IllegalArgumentException::class.java) { receiver.verifyNext(byteArrayOf()) }
        receiver.close(); assertThrows(NativePaymentException::class.java) { receiver.verifyReceipt(byteArrayOf(1)) }
    }
}

/** Test-only Java entry point to the canonical Kotlin facade, using an injected non-native driver. */
object NativePaymentJavaFixture {
    @JvmStatic fun linkedReturn(): NativePaymentVerifiedReturn {
        val backend = PaymentTestBackend()
        return NativePaymentVerifiedReceipt.owned(1, backend).use { original ->
            NativePaymentVerifiedReceipt.owned(2, backend).use { reverse ->
                NativePaymentVerifiedReturn.verify(original, reverse, "18446744073709551615", byteArrayOf(1))
            }
        }
    }
    @JvmStatic fun operation(): NativePaymentOperation = NativePaymentOperation.owned(1, PaymentTestBackend(), Executor { it.run() })
}

internal class PaymentTestBackend : NativePaymentBackend {
    private var next = 1L
    private val closes = mutableMapOf<PaymentOwnerKind, Int>()
    val borrowed = mutableMapOf<String, ByteArray>()
    val observed = mutableMapOf<String, ByteArray>()
    val actions = mutableListOf<PaymentAction>()
    val verifications = mutableListOf<Boolean>()
    var mapping = emptyList<String>()
    @Volatile var entered: CountDownLatch? = null
    @Volatile var release: CountDownLatch? = null
    @Volatile var waitFailure = false
    @Volatile var hasReceipt = false
    @Volatile var hasNotification = true
    @Volatile var creditStatus = 0
    @Volatile var cancelCount = 0
    @Synchronized private fun id(): Long { next++; return next }
    @Synchronized private fun capture(name: String, bytes: ByteArray) { borrowed[name] = bytes; observed[name] = bytes.copyOf() }
    @Synchronized fun closed(kind: PaymentOwnerKind) = closes[kind] ?: 0
    override fun session(config: ByteArray, genesis: ByteArray, pins: ByteArray, key: ByteArray, token: ByteArray, finalityKey: ByteArray): Long {
        for ((name, bytes) in listOf("config" to config, "genesis" to genesis, "pins" to pins, "key" to key, "token" to token, "finalityKey" to finalityKey)) capture(name, bytes)
        return id()
    }
    override fun payment(session: Long, intent: ByteArray, fees: ByteArray): Long { capture("intent", intent); capture("fees", fees); return id() }
    var hasLink = false
    var hasReturnTerms = false
    var returnFailure = false
    var missingLinkedReceipt = false
    val linkSelections = ArrayList<Boolean>()
    override fun fullReturn(session: Long, original: Long, expiry: ByteArray, fees: ByteArray): Long {
        capture("returnExpiry", expiry); capture("returnFees", fees)
        if (returnFailure) throw NativePaymentException(-1)
        hasReturnTerms = true; return id()
    }
    override fun returnTerms(operation: Long) = if (hasReturnTerms) "{\"intent\":{},\"fee_payment\":{},\"link\":{}}".toByteArray() else null
    override fun linkedReturn(outcome: Long) = if (hasLink) id() else 0L
    override fun linkedReceipt(linked: Long, original: Boolean): Long { linkSelections.add(original); return if (missingLinkedReceipt) 0L else id() }
    override fun returnLink(linked: Long) = "{\"original_network\":\"native\"}".toByteArray()
    override fun verifyReturn(original: Long, reverse: Long, expiry: ByteArray, fees: ByteArray): Long {
        capture("verifyReturnExpiry", expiry); capture("verifyReturnFees", fees)
        if (returnFailure) throw NativePaymentException(-1)
        return id()
    }
    override fun operationId(operation: Long) = "a".repeat(64).toByteArray()
    override fun start(operation: Long, action: PaymentAction, options: ByteArray): Long { actions.add(action); capture("options", options); return id() }
    override fun wait(call: Long): Long {
        entered?.countDown(); check(release?.await(5, TimeUnit.SECONDS) != false)
        if (waitFailure) throw NativePaymentException(-3)
        return id()
    }
    override fun cancel(call: Long) { cancelCount++ }
    override fun info(outcome: Long) = "{\"has_receipt\":true}".toByteArray()
    override fun receipt(outcome: Long) = if (hasReceipt) id() else 0L
    override fun projection(receipt: Long, projection: Int) = when (projection) { 0 -> "hash".toByteArray(); 1, 2 -> "{}".toByteArray(); else -> byteArrayOf(9) }
    override fun receiver(options: ByteArray, genesis: ByteArray, pins: ByteArray, intent: ByteArray): Long { capture("receiverPins", pins); capture("receiverIntent", intent); return id() }
    override fun verify(receiver: Long, bytes: ByteArray, execution: Boolean): Long { verifications.add(execution); return id() }
    override fun inbox(options: ByteArray) = id()
    private fun mapped(customer: ByteArray, destination: ByteArray) { mapping = listOf(String(customer, StandardCharsets.UTF_8), String(destination, StandardCharsets.UTF_8)) }
    override fun credit(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray): Int { mapped(customer, destination); return creditStatus }
    override fun notification(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray): ByteArray? { mapped(customer, destination); return if (hasNotification) byteArrayOf(8) else null }
    override fun acknowledge(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray) { mapped(customer, destination) }
    @Synchronized override fun close(handle: Long, kind: PaymentOwnerKind) { closes[kind] = (closes[kind] ?: 0) + 1 }
}
