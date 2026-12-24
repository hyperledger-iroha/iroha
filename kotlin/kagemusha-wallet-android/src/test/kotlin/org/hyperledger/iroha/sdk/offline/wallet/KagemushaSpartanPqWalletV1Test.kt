// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline.wallet

import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.offline.IrohaPeerCanonicalPayload
import org.hyperledger.iroha.sdk.offline.IrohaPeerPayloadKind
import org.hyperledger.iroha.sdk.offline.IrohaPeerPayloadProfile
import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqAuthorityV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqMessageV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerSpartanPqPinV1
import org.hyperledger.iroha.sdk.offline.IrohaPeerWireMessageV1
import org.hyperledger.iroha.sdk.testing.MlDsa65TestVectors
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test

/**
 * Pure ML-DSA-65 signatures on the transport vectors from core-jvm's IrohaPeerSpartanPqV1Test.
 * Public test seeds and framing inputs exercise authentication only. They cannot authorize a
 * native debit or credit. The JVM never substitutes a signer for an Android wallet key.
 * Every accepted exchange needs the native verifier, so those cases run with the host JNI bridge.
 */
class KagemushaSpartanPqWalletV1Test {
    private val parameters = ByteArray(32) { 0x11 }
    private val issuer = key(44)
    private val receiverKey = key(42)
    private val payerKey = key(43)
    private val authority = IrohaPeerSpartanPqAuthorityV1(parameters, ByteArray(32) { 0x55 }, issuer.publicKey)
    private val receiver = IrohaPeerSpartanPqPinV1(credential(3, 33, G), receiverKey.publicKey)
    private val payer = IrohaPeerSpartanPqPinV1(credential(5, 34, TWO_G), payerKey.publicKey)
    private val receiverProof by lazy { sign(issuer, authority.authorizationDigest(receiver)) }
    private val payerProof by lazy { sign(issuer, authority.authorizationDigest(payer)) }

    private fun exchange(
        local: ByteArray = receiver.publicKey(),
        installed: ByteArray = parameters,
        root: IrohaPeerSpartanPqAuthorityV1 = authority,
        receiverAuthorization: ByteArray = receiverProof,
        payerAuthorization: ByteArray = payerProof,
    ) = SpartanPqExchangeV1(installed, local, root, receiver, receiverAuthorization, payer, payerAuthorization)

    @Test fun `an exchange fails closed without the native verifier`() {
        assertFalse(NativeSignerBridge.isNativeAvailable(), "This case needs a JVM without the bridge")
        val unverified = ByteArray(3_309) { 1 }
        val failure = assertFailsWith<IllegalStateException> {
            exchange(receiverAuthorization = unverified, payerAuthorization = unverified)
        }
        assertEquals("connect_norito_bridge is not available in this runtime", failure.message)
    }

    @Test @Tag("host-native") fun `only the enrolled local role can act`() {
        val receiving = exchange()
        receiving.requireReceiver()
        assertFailsWith<IllegalStateException> { receiving.requirePayer() }
        val paying = exchange(local = payer.publicKey())
        paying.requirePayer()
        assertFailsWith<IllegalStateException> { paying.requireReceiver() }
        assertFailsWith<IllegalArgumentException> { exchange(local = issuer.publicKey) }
        assertFailsWith<IllegalArgumentException> { exchange(installed = ByteArray(32) { 0x12 }) }
    }

    @Test @Tag("host-native") fun `both issuer authorizations are mandatory under the current policy`() {
        val rotated = IrohaPeerSpartanPqAuthorityV1(parameters, ByteArray(32) { 0x56 }, issuer.publicKey)
        assertFailsWith<IllegalArgumentException> { exchange(root = rotated) }
        assertFailsWith<IllegalArgumentException> { exchange(receiverAuthorization = payerProof) }
        assertFailsWith<IllegalArgumentException> { exchange(payerAuthorization = receiverProof) }
        assertFailsWith<IllegalArgumentException> { exchange(receiverAuthorization = receiverProof.copyOf(3308)) }
        assertFailsWith<IllegalArgumentException> { exchange(payerAuthorization = payerProof + 0.toByte()) }
        val selfSigned = sign(payerKey, authority.authorizationDigest(payer))
        assertFailsWith<IllegalArgumentException> { exchange(payerAuthorization = selfSigned) }
    }

    @Test @Tag("host-native") fun `native handoff retains the exact verified authorization bytes`() {
        val incomingReceiver = receiverProof.copyOf()
        val incomingPayer = payerProof.copyOf()
        val verified = exchange(receiverAuthorization = incomingReceiver, payerAuthorization = incomingPayer)
        incomingReceiver.fill(0)
        incomingPayer.fill(0)
        verified.receiverAuthorization().fill(0)
        verified.payerAuthorization().fill(0)
        assertContentEquals(receiverProof, verified.receiverAuthorization())
        assertContentEquals(payerProof, verified.payerAuthorization())
    }

    @Test @Tag("host-native") fun `pair verification authenticates each role and the exact preceding request`() {
        val receiving = exchange()
        val paying = exchange(local = payer.publicKey())
        val first = request(receiver.credential())
        val second = message(
            IrohaPeerPayloadKind.PAYMENT,
            "KWPYPC1\u0000".toByteArray() + byteArrayOf(0, 0, 0, 1, 0, 0, 0, 1, 65, 66),
        )
        val quoteDigest = receiving.transcript.digest(first)
        val paymentDigest = paying.transcript.digest(first, second)
        val quote = transfer(first, sign(receiverKey, quoteDigest))
        val payment = transfer(second, sign(payerKey, paymentDigest))
        receiving.verifyPair(quote, payment)
        paying.verifyPair(quote, payment)

        assertFailsWith<IllegalArgumentException> {
            receiving.verifyPair(transfer(first, sign(payerKey, quoteDigest)), payment)
        }
        assertFailsWith<IllegalArgumentException> {
            paying.verifyPair(quote, transfer(second, sign(receiverKey, paymentDigest)))
        }
        val other = request(receiver.credential(), 98)
        val otherQuote = transfer(other, sign(receiverKey, receiving.transcript.digest(other)))
        // Both quotes have valid receiver endorsements. Only the first was signed by the payer.
        assertFailsWith<IllegalArgumentException> { receiving.verifyPair(otherQuote, payment) }
        assertFailsWith<IllegalArgumentException> { paying.verifyPair(payment, quote) }
    }

    private companion object {
        const val G = "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296" +
            "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"
        const val TWO_G = "047cf27b188d034f7e8a52380304b51ac3c08969e277f21b35a60b48fc47669978" +
            "07775510db8ed040293d9ac69f7430dbba7dade63ce982299e04b79d227873d1"

        fun key(seed: Int) = MlDsa65TestVectors.key(seed)

        fun sign(key: MlDsa65TestVectors.Key, bytes: ByteArray): ByteArray = key.sign(bytes)

        fun hex(value: String): ByteArray = value.chunked(2).map { it.toInt(16).toByte() }.toByteArray()

        fun credential(wallet: Int, fill: Int, publicKey: String): ByteArray =
            byteArrayOf(1, 0) + ByteArray(32) { 0x51 } + ByteArray(32) { 0x52 } +
                ByteArray(32) { wallet.toByte() } + ByteArray(32) { (wallet + 1).toByte() } +
                hex(publicKey) + ByteArray(401) { fill.toByte() }

        fun request(credential: ByteArray, lastByte: Byte = 97): IrohaPeerWireMessageV1 {
            val frame = ByteArray(1_267)
            "KWRQAC1\u0000".toByteArray().copyInto(frame)
            byteArrayOf(0, 0, 4, -30, 0, 0, 0, 1).copyInto(frame, 8)
            credential.copyInto(frame, 16, 0, 66)
            credential.copyInto(frame, 16 + 130, 66, 130)
            frame[16 + 242] = 7
            frame[16 + 386] = 4
            frame[16 + 418] = 9
            credential.copyInto(frame, 498)
            credential.copyInto(frame, 1_094, 0, 34)
            frame[1_094 + 34] = 1
            frame[1_094 + 35] = 4
            frame[frame.lastIndex] = lastByte
            return message(IrohaPeerPayloadKind.REQUEST, frame)
        }

        fun message(kind: IrohaPeerPayloadKind, body: ByteArray) = IrohaPeerWireMessageV1(
            IrohaPeerCanonicalPayload(IrohaPeerPayloadProfile.KAGEMUSHA_SPARTAN_PAYMENT_V3, kind, 3, body),
        )

        fun transfer(original: IrohaPeerWireMessageV1, signature: ByteArray) =
            IrohaPeerSpartanPqMessageV1.decode(
                IrohaPeerSpartanPqMessageV1(original, signature).encode(), original.canonicalPayload.kind,
            )
    }
}
