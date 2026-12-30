package org.hyperledger.iroha.sdk.client

import org.hyperledger.iroha.sdk.privacy.PrivacyNativeBridge

/** Local bridge errors; original payment errors remain in the native outcome owner. */
class NativePaymentException(@JvmField val code: Int) : IllegalStateException(
    when (code) {
        -1 -> "Invalid native payment input"
        -2 -> "Native payment owner is closed or has a different type"
        -3 -> "Native payment local resource unavailable"
        -4 -> "Native payment call is already consumed or busy"
        -101 -> "The exact current native payment bridge is unavailable"
        else -> "Native payment boundary failed (code $code)"
    },
)

/** Exact JNI declarations for the common Rust payment owners. */
internal object NativePaymentNative {
    @JvmStatic external fun revision(): Int
    @JvmStatic external fun sessionOpen(config: ByteArray, genesis: ByteArray, pins: ByteArray, key: ByteArray, token: ByteArray, finalityKey: ByteArray): Long
    @JvmStatic external fun operationCreate(id: Long, intent: ByteArray, fees: ByteArray): Long
    @JvmStatic external fun fullReturnCreate(id: Long, original: Long, expiry: ByteArray, fees: ByteArray): Long
    @JvmStatic external fun operationReturnTerms(id: Long): Long
    @JvmStatic external fun outcomeLinkedReturn(id: Long): Long
    @JvmStatic external fun linkedReturnOriginal(id: Long): Long
    @JvmStatic external fun linkedReturnReverse(id: Long): Long
    @JvmStatic external fun linkedReturnLink(id: Long): Long
    @JvmStatic external fun fullReturnVerify(original: Long, reverse: Long, expiry: ByteArray, fees: ByteArray): Long
    @JvmStatic external fun operationId(id: Long): Long
    @JvmStatic external fun startSubmit(id: Long, options: ByteArray): Long
    @JvmStatic external fun startResume(id: Long, options: ByteArray): Long
    @JvmStatic external fun startRecover(id: Long, options: ByteArray): Long
    @JvmStatic external fun callWait(id: Long): Long
    @JvmStatic external fun callCancel(id: Long): Int
    @JvmStatic external fun outcomeInfo(id: Long): Long
    @JvmStatic external fun outcomeReceipt(id: Long): Long
    @JvmStatic external fun receiptBytes(id: Long, projection: Int): Long
    @JvmStatic external fun receiverOpen(options: ByteArray, genesis: ByteArray, pins: ByteArray, intent: ByteArray): Long
    @JvmStatic external fun receiverVerifyNext(id: Long, evidence: ByteArray): Long
    @JvmStatic external fun receiverReceipt(id: Long, evidence: ByteArray): Long
    @JvmStatic external fun inboxOpen(options: ByteArray): Long
    @JvmStatic external fun inboxCredit(id: Long, receipt: Long, customer: ByteArray, destination: ByteArray): Int
    @JvmStatic external fun inboxNotification(id: Long, receipt: Long, customer: ByteArray, destination: ByteArray): Long
    @JvmStatic external fun inboxAcknowledge(id: Long, receipt: Long, customer: ByteArray, destination: ByteArray): Int
    @JvmStatic external fun close(id: Long, kind: Int): Int
    @JvmStatic external fun bytesRead(id: Long): ByteArray?
}

internal enum class PaymentOwnerKind(val code: Int) { SESSION(0), OPERATION(1), CALL(2), OUTCOME(3), RECEIPT(4), INBOX(5), RECEIVER(6), BYTES(7), LINKED_RETURN(8) }
internal enum class PaymentAction { SUBMIT, RESUME, RECOVER }
internal interface NativePaymentBackend {
    fun session(config: ByteArray, genesis: ByteArray, pins: ByteArray, key: ByteArray, token: ByteArray, finalityKey: ByteArray): Long
    fun payment(session: Long, intent: ByteArray, fees: ByteArray): Long
    fun fullReturn(session: Long, original: Long, expiry: ByteArray, fees: ByteArray): Long
    fun returnTerms(operation: Long): ByteArray?
    fun linkedReturn(outcome: Long): Long
    fun linkedReceipt(linked: Long, original: Boolean): Long
    fun returnLink(linked: Long): ByteArray
    fun verifyReturn(original: Long, reverse: Long, expiry: ByteArray, fees: ByteArray): Long
    fun operationId(operation: Long): ByteArray
    fun start(operation: Long, action: PaymentAction, options: ByteArray): Long
    fun wait(call: Long): Long
    fun cancel(call: Long)
    fun info(outcome: Long): ByteArray
    fun receipt(outcome: Long): Long
    fun projection(receipt: Long, projection: Int): ByteArray
    fun receiver(options: ByteArray, genesis: ByteArray, pins: ByteArray, intent: ByteArray): Long
    fun verify(receiver: Long, bytes: ByteArray, execution: Boolean): Long
    fun inbox(options: ByteArray): Long
    fun credit(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray): Int
    fun notification(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray): ByteArray?
    fun acknowledge(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray)
    fun close(handle: Long, kind: PaymentOwnerKind)
}
internal fun paymentHandle(handle: Long, optional: Boolean = false): Long {
    if (handle < 0) throw NativePaymentException(handle.toInt())
    if (handle == 0L && !optional) throw NativePaymentException(-100)
    return handle
}
private fun paymentStatus(status: Int) { if (status != 0) throw NativePaymentException(status) }
internal object JniNativePaymentBackend : NativePaymentBackend {
    fun requireAvailable(): NativePaymentBackend {
        if (!PrivacyNativeBridge.isNativeAvailable()) throw NativePaymentException(-101)
        val revision = try { NativePaymentNative.revision() } catch (_: LinkageError) { throw NativePaymentException(-101) }
        if (revision != 1) throw NativePaymentException(-101)
        return this
    }
    private fun output(handle: Long, optional: Boolean = false): ByteArray? {
        paymentHandle(handle, optional)
        if (handle == 0L) return null
        try {
            val bytes = NativePaymentNative.bytesRead(handle) ?: throw NativePaymentException(-100)
            if (bytes.size > 36 * 1024 * 1024) throw NativePaymentException(-100)
            return bytes
        } finally { NativePaymentNative.close(handle, PaymentOwnerKind.BYTES.code) }
    }
    override fun session(config: ByteArray, genesis: ByteArray, pins: ByteArray, key: ByteArray, token: ByteArray, finalityKey: ByteArray) = paymentHandle(NativePaymentNative.sessionOpen(config, genesis, pins, key, token, finalityKey))
    override fun payment(session: Long, intent: ByteArray, fees: ByteArray) = paymentHandle(NativePaymentNative.operationCreate(session, intent, fees))
    override fun fullReturn(session: Long, original: Long, expiry: ByteArray, fees: ByteArray) = paymentHandle(NativePaymentNative.fullReturnCreate(session, original, expiry, fees))
    override fun returnTerms(operation: Long) = output(NativePaymentNative.operationReturnTerms(operation), true)
    override fun linkedReturn(outcome: Long) = paymentHandle(NativePaymentNative.outcomeLinkedReturn(outcome), true)
    override fun linkedReceipt(linked: Long, original: Boolean) = paymentHandle(if (original) NativePaymentNative.linkedReturnOriginal(linked) else NativePaymentNative.linkedReturnReverse(linked))
    override fun returnLink(linked: Long) = requireNotNull(output(NativePaymentNative.linkedReturnLink(linked)))
    override fun verifyReturn(original: Long, reverse: Long, expiry: ByteArray, fees: ByteArray) = paymentHandle(NativePaymentNative.fullReturnVerify(original, reverse, expiry, fees))
    override fun operationId(operation: Long) = requireNotNull(output(NativePaymentNative.operationId(operation)))
    override fun start(operation: Long, action: PaymentAction, options: ByteArray) = paymentHandle(when (action) {
        PaymentAction.SUBMIT -> NativePaymentNative.startSubmit(operation, options)
        PaymentAction.RESUME -> NativePaymentNative.startResume(operation, options)
        PaymentAction.RECOVER -> NativePaymentNative.startRecover(operation, options)
    })
    override fun wait(call: Long) = paymentHandle(NativePaymentNative.callWait(call))
    override fun cancel(call: Long) = paymentStatus(NativePaymentNative.callCancel(call))
    override fun info(outcome: Long) = requireNotNull(output(NativePaymentNative.outcomeInfo(outcome)))
    override fun receipt(outcome: Long) = paymentHandle(NativePaymentNative.outcomeReceipt(outcome), true)
    override fun projection(receipt: Long, projection: Int) = requireNotNull(output(NativePaymentNative.receiptBytes(receipt, projection)))
    override fun receiver(options: ByteArray, genesis: ByteArray, pins: ByteArray, intent: ByteArray) = paymentHandle(NativePaymentNative.receiverOpen(options, genesis, pins, intent))
    override fun verify(receiver: Long, bytes: ByteArray, execution: Boolean) = paymentHandle(if (execution) NativePaymentNative.receiverReceipt(receiver, bytes) else NativePaymentNative.receiverVerifyNext(receiver, bytes))
    override fun inbox(options: ByteArray) = paymentHandle(NativePaymentNative.inboxOpen(options))
    override fun credit(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray): Int {
        val status = NativePaymentNative.inboxCredit(inbox, receipt, customer, destination)
        if (status !in 0..2) throw NativePaymentException(if (status < 0) status else -100)
        return status
    }
    override fun notification(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray) = output(NativePaymentNative.inboxNotification(inbox, receipt, customer, destination), true)
    override fun acknowledge(inbox: Long, receipt: Long, customer: ByteArray, destination: ByteArray) = paymentStatus(NativePaymentNative.inboxAcknowledge(inbox, receipt, customer, destination))
    override fun close(handle: Long, kind: PaymentOwnerKind) = paymentStatus(NativePaymentNative.close(handle, kind.code))
}
