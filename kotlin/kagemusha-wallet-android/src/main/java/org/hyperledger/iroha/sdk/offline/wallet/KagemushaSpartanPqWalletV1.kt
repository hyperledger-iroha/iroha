// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
package org.hyperledger.iroha.sdk.offline.wallet

import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqAuthorityV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqMessageV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqPinV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerWireMessageV1

/**
 * An authenticated exchange over an admitted, caller-owned Spartan wallet.
 *
 * Create for one exchange on a worker thread. Provision the current authority independently
 * of the carrier. Discard this object when policy changes. A caller requiring this profile
 * must never retry rejected records through a bare IPM1 API. Existing proof, protected
 * confirmation and durable release requirements apply unchanged. Only the endorsements
 * provide post-quantum authentication.
 */
class KagemushaSpartanPqWalletV1(
    private val wallet: KagemushaSpartanWalletV1,
    private val key: KagemushaAndroidPqKeyV1,
    authority: IrohaPeerSpartanPqAuthorityV1,
    receiver: IrohaPeerSpartanPqPinV1,
    receiverAuthorization: ByteArray,
    payer: IrohaPeerSpartanPqPinV1,
    payerAuthorization: ByteArray,
) {
    private val exchange = SpartanPqExchangeV1(
        wallet.parameterId(), key.publicKey(), authority, receiver, receiverAuthorization, payer, payerAuthorization,
    )
    private val transcript = exchange.transcript

    /** Issue or recover the native quote by its durable request ID and sign the exact original. */
    @JvmOverloads
    fun issueRequest(
        requestId: ByteArray,
        amount: KagemushaWalletUInt128V1,
        feeSchedule: ByteArray = byteArrayOf(),
        feeCertificate: ByteArray = byteArrayOf(),
    ): IrohaPeerSpartanPqMessageV1 {
        exchange.requireReceiver()
        key.requireAvailable()
        val original = wallet.issueOpenRequest(requestId, amount, feeSchedule, feeCertificate)
        return endorse(original)
    }

    /** Return the usual native review. The payer must still complete protected debit confirmation. */
    fun prepareSend(request: IrohaPeerSpartanPqMessageV1): KagemushaSpartanReviewV1 {
        exchange.requirePayer()
        key.requireAvailable()
        // Native verifies the issuer, the request signature and the admitted payer before review.
        return wallet.preparePq(exchange, request, null, null)
    }

    /**
     * Sign only the durable Send after checking the proof and both parties' terms.
     * Null means no deliverable Payment. Retry the same operation after an interruption.
     */
    fun releasedPayment(
        sendOperationId: ByteArray,
        request: IrohaPeerSpartanPqMessageV1,
    ): IrohaPeerSpartanPqMessageV1? {
        exchange.requirePayer()
        val id = operationId(sendOperationId)
        transcript.verify(request.signature(), request.message)
        val released = wallet.releasedPeerPayment(id) ?: return null
        wallet.verifyPqPayment(exchange, id, released, request)
        return endorse(request.message, released)
    }

    /** Obtain a Receive review only for the protected opening and a fully verified incoming proof. */
    fun prepareReceive(
        requestId: ByteArray,
        request: IrohaPeerSpartanPqMessageV1,
        payment: IrohaPeerSpartanPqMessageV1,
    ): KagemushaSpartanReviewV1 {
        exchange.requireReceiver()
        val id = operationId(requestId)
        key.requireAvailable()
        // Native validates both signatures before invoking the wallet's regular Receive.
        return wallet.preparePq(exchange, request, id, payment)
    }

    /** Sign the actual released outcome of this exact Payment, including a possible burn. */
    fun releasedCreditStatus(
        requestId: ByteArray,
        receiveOperationId: ByteArray,
        request: IrohaPeerSpartanPqMessageV1,
        payment: IrohaPeerSpartanPqMessageV1,
    ): IrohaPeerSpartanPqMessageV1 {
        exchange.requireReceiver()
        val id = operationId(requestId)
        val operation = operationId(receiveOperationId)
        exchange.verifyPair(request, payment)
        wallet.verifyPqPayment(exchange, id, payment.message, request)
        val received = wallet.receivedCreditStatus(id, operation, payment.message)
        return endorse(request.message, payment.message, received.message)
    }

    /** Verify all three endorsements and the native receiver outcome against this released Send. */
    fun verifyCreditStatus(
        sendOperationId: ByteArray,
        request: IrohaPeerSpartanPqMessageV1,
        payment: IrohaPeerSpartanPqMessageV1,
        status: IrohaPeerSpartanPqMessageV1,
    ): KagemushaSpartanCreditOutcomeV1 {
        exchange.requirePayer()
        val id = operationId(sendOperationId)
        exchange.verifyPair(request, payment)
        transcript.verify(status.signature(), request.message, payment.message, status.message)
        val released = requireNotNull(wallet.releasedPeerPayment(id)) { "Send has no released Payment" }
        require(released.encode().contentEquals(payment.original())) { "Payment differs from released Send" }
        wallet.verifyPqPayment(exchange, id, released, request)
        return wallet.verifyCreditStatus(id, request.message, status.message)
    }

    /** Archive only after the payer has verified a positive credit for this exact Send. */
    fun prepareArchiveSent(
        sendOperationId: ByteArray,
        request: IrohaPeerSpartanPqMessageV1,
        payment: IrohaPeerSpartanPqMessageV1,
        status: IrohaPeerSpartanPqMessageV1,
    ): KagemushaSpartanReviewV1 {
        val id = operationId(sendOperationId)
        require(verifyCreditStatus(id, request, payment, status) == KagemushaSpartanCreditOutcomeV1.CREDITED)
        return wallet.prepareArchiveSent(id, status.message)
    }

    private fun endorse(
        request: IrohaPeerWireMessageV1,
        payment: IrohaPeerWireMessageV1? = null,
        status: IrohaPeerWireMessageV1? = null,
    ): IrohaPeerSpartanPqMessageV1 {
        val signature = key.signDigest(transcript.digest(request, payment, status))
        transcript.verify(signature, request, payment, status)
        return IrohaPeerSpartanPqMessageV1(status ?: payment ?: request, signature)
    }

    private fun operationId(original: ByteArray): ByteArray {
        require(original.size == 32)
        return original.copyOf().also { id -> require(id.any { it.toInt() != 0 }) }
    }
}

/** Immutable, issuer-checked exchange inputs shared by the managed and native checks. */
internal class SpartanPqExchangeV1(
    parameterId: ByteArray,
    localKey: ByteArray,
    val authority: IrohaPeerSpartanPqAuthorityV1,
    val receiver: IrohaPeerSpartanPqPinV1,
    receiverAuthorization: ByteArray,
    val payer: IrohaPeerSpartanPqPinV1,
    payerAuthorization: ByteArray,
) {
    val transcript = IrohaPeerSpartanPqV1(authority, receiver, payer)
    private val receiverProof: ByteArray
    private val payerProof: ByteArray
    val isReceiver = localKey.contentEquals(receiver.publicKey())

    init {
        require(authority.parameterId().contentEquals(parameterId)) { "Wrong installed Spartan parameters" }
        require(isReceiver || localKey.contentEquals(payer.publicKey())) { "Local key is not a participant" }
        require(receiverAuthorization.size == 3309 && payerAuthorization.size == 3309)
        receiverProof = receiverAuthorization.copyOf()
        payerProof = payerAuthorization.copyOf()
        authority.verify(receiver, receiverProof)
        authority.verify(payer, payerProof)
    }

    fun receiverAuthorization(): ByteArray = receiverProof.copyOf()
    fun payerAuthorization(): ByteArray = payerProof.copyOf()
    fun requireReceiver() = check(isReceiver) { "Receiver key required" }
    fun requirePayer() = check(!isReceiver) { "Payer key required" }

    fun verifyPair(request: IrohaPeerSpartanPqMessageV1, payment: IrohaPeerSpartanPqMessageV1) {
        transcript.verify(request.signature(), request.message)
        transcript.verify(payment.signature(), request.message, payment.message)
    }
}
