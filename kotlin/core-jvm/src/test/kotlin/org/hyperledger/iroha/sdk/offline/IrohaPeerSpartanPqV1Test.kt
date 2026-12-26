// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.offline

import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.norito.CRC64
import org.hyperledger.iroha.sdk.testing.MlDsa65TestVectors

/** Real detached signatures over transport test vectors. Monetary acceptance belongs to Native. */
class IrohaPeerSpartanPqV1Test {
    private val receiverKey = privateKey(42)
    private val payerKey = privateKey(43)
    private val receiverCredential = credential(3, 33, G)
    private val payerCredential = credential(5, 34, TWO_G)
    private val receiver = IrohaPeerSpartanPqPinV1(receiverCredential, receiverKey.publicKey)
    private val payer = IrohaPeerSpartanPqPinV1(payerCredential, payerKey.publicKey)
    private val parameters = ByteArray(32) { 0x11 }
    private val policy = ByteArray(32) { 0x55 }
    private val issuer = privateKey(44).publicKey
    private val authority = IrohaPeerSpartanPqAuthorityV1(parameters, policy, issuer)
    private val exchange = IrohaPeerSpartanPqV1(authority, receiver, payer)
    private val request = openRequest(receiverCredential)
    private val payment = message(
        IrohaPeerPayloadKind.PAYMENT,
        "KWPYPC1\u0000".toByteArray() + byteArrayOf(0, 0, 0, 1, 0, 0, 0, 1, 65, 66),
    )
    private val status = message(
        IrohaPeerPayloadKind.CREDITED,
        "KGSCST3\u0000".toByteArray() + ByteArray(184) + byteArrayOf(90),
    )

    @Test
    fun pureMlDsa65AuthenticatesEachExactIpm1Transcript() {
        // Cross-checked with Python hashlib (including the BLAKE2b-256 IPM1 hashes)
        // and OpenSSL raw ML-DSA public keys for receiver, payer and issuer seeds 42, 43 and 44.
        val first = exchange.digest(request)
        val second = exchange.digest(request, payment)
        val third = exchange.digest(request, payment, status)
        assertContentEquals(hex("1a96b6ff683f207d4cf682c93aa9f771b24df1033e09c2f7732d06bb0c299b4f" +
            "1e3e9614ba81b0aa124eeed9e91eb33c"), first)
        assertContentEquals(hex("a171447dff6dd45718ca9b1eede1bf38d273900fcd40d4471c3d627199d69b35" +
            "475cc31fc87a9dd1ae10ef4c9cc044b6"), second)
        assertContentEquals(hex("9f2233a9017ae67da7c03d99bc30bd12930e9ebe7d14bcf38b724d8f420241ab" +
            "7ece1ff702ec91a7ba1b35a3880c3772"), third)
        val quoteSig = sign(receiverKey, first)
        val paySig = sign(payerKey, second)
        val ackSig = sign(receiverKey, third)
        assertEquals(3_309, quoteSig.size)
        exchange.verify(quoteSig, IrohaPeerWireMessageV1.decode(request.encode()))
        exchange.verify(paySig, request, payment)
        exchange.verify(ackSig, request, payment, status)
        rejected { exchange.verify(sign(payerKey, first), request) }
        rejected { exchange.verify(sign(receiverKey, second), request, payment) }
        rejected { exchange.verify(sign(payerKey, third), request, payment, status) }
        rejected { exchange.verify(quoteSig, request, payment, status) }
        for (bad in listOf(quoteSig.changed(1), quoteSig.copyOf(3_308), quoteSig + 0.toByte(), ByteArray(3_309))) {
            rejected { exchange.verify(bad, request) }
        }
    }

    @Test
    fun independentSignaturesVerifyAndEveryAlteredPartIsRejected() {
        val quote = MlDsa65TestVectors.signature("request")
        val paid = MlDsa65TestVectors.signature("payment")
        val credited = MlDsa65TestVectors.signature("status")
        exchange.verify(quote, request)
        exchange.verify(paid, request, payment)
        exchange.verify(credited, request, payment, status)
        // A genuine signature for one stage never stands for another.
        rejected { exchange.verify(paid, request) }
        rejected { exchange.verify(quote, request, payment) }
        rejected { exchange.verify(quote, request, payment, status) }
        // First and last bytes of the 48-byte challenge, the 3,200-byte response, and the hint's
        // 55 indices and six row ends.
        for (offset in listOf(0, 47, 48, 3_247, 3_248, 3_302, 3_303, 3_308)) {
            rejected { exchange.verify(paid.changed(offset), request, payment) }
        }
        for (length in listOf(0, 1, 3_308, 3_310, 4_627)) {
            rejected { exchange.verify(paid.copyOf(length), request, payment) }
        }
        // The payer's genuine signature over this exact digest, but under a nonempty context.
        rejected { exchange.verify(MlDsa65TestVectors.signature("paymentWithContext"), request, payment) }
    }

    /** The native verifier refuses two inputs that no public call can pass to it. */
    @Test
    fun allZeroKeysAndEmptyMessagesAreRefusedByTheCallersAndByTheVerifier() {
        fun refused(reason: String, key: ByteArray, message: ByteArray, signature: ByteArray) {
            val direct = assertFailsWith<IllegalArgumentException> {
                NativeSignerBridge.verifyDetached(SigningAlgorithm.ML_DSA, key, message, signature)
            }
            assertEquals(reason, direct.message)
            val shared = assertFailsWith<IllegalArgumentException> {
                verifySpartanPqSignatureV1(key, signature) { message }
            }
            assertEquals(reason, shared.message)
        }
        // Anyone can satisfy the verification equation under an all-zero key. This signature does.
        val zero = ByteArray(1_952)
        rejected { IrohaPeerSpartanPqPinV1(payerCredential, zero) }
        rejected { IrohaPeerSpartanPqAuthorityV1(parameters, policy, zero) }
        refused("invalid public key bytes", zero, exchange.digest(request),
            MlDsa65TestVectors.signature("allZeroKeyForgery"))

        // Every transcript is a 48-byte digest, so the genuine signature over zero bytes has no use.
        for (digest in listOf(
            exchange.digest(request), exchange.digest(request, payment), exchange.digest(request, payment, status),
        )) assertEquals(48, digest.size)
        refused("message must not be empty", payerKey.publicKey, ByteArray(0),
            MlDsa65TestVectors.signature("emptyMessage"))
    }

    @Test
    fun earlierOriginalsAndPayerSelectionRemainBound() {
        val first = sign(receiverKey, exchange.digest(request))
        val second = sign(payerKey, exchange.digest(request, payment))
        val third = sign(receiverKey, exchange.digest(request, payment, status))
        val otherRequest = changedMessage(request, request.canonicalPayload.byteCount - 1)
        val otherPayment = changedMessage(payment, payment.canonicalPayload.byteCount - 1)
        rejected { exchange.verify(first, otherRequest) }
        rejected { exchange.verify(second, otherRequest, payment) }
        rejected { exchange.verify(second, request, otherPayment) }
        rejected { exchange.verify(third, otherRequest, payment, status) }
        rejected { exchange.verify(third, request, otherPayment, status) }
        rejected { exchange.verify(third, request, payment, changedMessage(status, 8)) }
        rejected { exchange.digest(openRequest(receiverCredential.changed(500))) }
        rejected { exchange.digest(request, status = status) }
        rejected { exchange.digest(request, status) }
        rejected { exchange.digest(request, payment, payment) }
        rejected { exchange.digest(payment) }
        val otherParameters = IrohaPeerSpartanPqAuthorityV1(parameters.changed(1), policy, issuer)
        rejected { IrohaPeerSpartanPqV1(otherParameters, receiver, payer).verify(first, request) }
        val different = IrohaPeerSpartanPqV1(authority, receiver,
            IrohaPeerSpartanPqPinV1(payerCredential.changed(500), payerKey.publicKey))
        different.verify(first, request)
        rejected { different.verify(second, request, payment) }
        rejected { different.verify(third, request, payment, status) }
        val otherKey = IrohaPeerSpartanPqV1(authority, receiver,
            IrohaPeerSpartanPqPinV1(payerCredential, privateKey(45).publicKey))
        otherKey.verify(first, request)
        rejected { otherKey.verify(third, request, payment, status) }
    }

    @Test
    fun everyEndorsementRequiresTheOriginalPolicyAndIssuer() {
        val quote = sign(receiverKey, exchange.digest(request))
        val paid = sign(payerKey, exchange.digest(request, payment))
        val credited = sign(receiverKey, exchange.digest(request, payment, status))
        exchange.verify(quote, request)
        exchange.verify(paid, request, payment)
        exchange.verify(credited, request, payment, status)
        for (rotated in listOf(
            IrohaPeerSpartanPqAuthorityV1(parameters, policy.changed(0), issuer),
            IrohaPeerSpartanPqAuthorityV1(parameters, policy, privateKey(45).publicKey),
        )) {
            val current = IrohaPeerSpartanPqV1(rotated, receiver, payer)
            rejected { current.verify(quote, request) }
            rejected { current.verify(paid, request, payment) }
            rejected { current.verify(credited, request, payment, status) }
        }
    }

    @Test
    fun checksNativeCompletedRequestAgainstBothIdentities() {
        val open = IrohaPeerSpartanOpenRequestV3(request.canonicalPayload.bytes).request()
        val completed = open.copyOf()
        payerCredential.copyInto(completed, 66, 66, 130)
        completed[194] = 1
        exchange.requireCompletedRequest(completed)
        rejected { exchange.requireCompletedRequest(open) }
        for (i in listOf(0, 2, 34, 66, 98, 130, 162, 193)) {
            rejected { exchange.requireCompletedRequest(completed.changed(i)) }
        }
        rejected { exchange.requireCompletedRequest(completed.copyOf(481)) }
        rejected { exchange.requireCompletedRequest(completed + 0.toByte()) }
    }

    @Test
    fun validatesPinsBeforeAnyExchange() {
        fun pin(bytes: ByteArray) = IrohaPeerSpartanPqPinV1(bytes, payerKey.publicKey)
        rejected { pin(payerCredential.copyOf(595)) }
        rejected { pin(payerCredential + 0.toByte()) }
        rejected { pin(payerCredential.changed(0)) }
        for (offset in listOf(2, 34, 66, 98)) {
            rejected { pin(payerCredential.copyOf().apply { fill(0, offset, offset + 32) }) }
        }
        rejected { pin(payerCredential.changed(130)) }
        rejected { pin(payerCredential.changed(194)) }
        rejected { pin(payerCredential.copyOf().apply { fill(0, 532, 596) }) }
        for (key in listOf(ByteArray(1_952), ByteArray(1_951) { 1 }, ByteArray(1_953) { 1 })) {
            rejected { IrohaPeerSpartanPqPinV1(payerCredential, key) }
        }
        for (id in listOf(ByteArray(32), ByteArray(31) { 1 }, ByteArray(33) { 1 })) {
            rejected { IrohaPeerSpartanPqV1(IrohaPeerSpartanPqAuthorityV1(id, policy, issuer), receiver, payer) }
        }
        for (offset in listOf(2, 34)) {
            rejected { IrohaPeerSpartanPqV1(authority, receiver, pin(payerCredential.changed(offset))) }
        }
        val sameWallet = payerCredential.copyOf()
        receiverCredential.copyInto(sameWallet, 66, 66, 98)
        rejected { IrohaPeerSpartanPqV1(authority, receiver, pin(sameWallet)) }
        val sameDevice = payerCredential.copyOf()
        receiverCredential.copyInto(sameDevice, 130, 130, 195)
        rejected { IrohaPeerSpartanPqV1(authority, receiver, pin(sameDevice)) }
        rejected {
            IrohaPeerSpartanPqV1(authority, receiver, IrohaPeerSpartanPqPinV1(payerCredential, receiverKey.publicKey))
        }
    }

    @Test
    fun inputsAndOutputsAreDefensiveCopies() {
        val key = receiverKey.publicKey
        val credential = receiverCredential.copyOf()
        val pin = IrohaPeerSpartanPqPinV1(credential, key)
        val expected = exchange.digest(request, payment)
        parameters.fill(0)
        policy.fill(0)
        issuer.fill(0)
        authority.policyDigest().fill(0)
        authority.issuerKey().fill(0)
        key.fill(0)
        credential.fill(0)
        pin.credential().fill(0)
        pin.publicKey().fill(0)
        exchange.digest(request, payment).fill(0)
        assertContentEquals(receiverCredential, pin.credential())
        assertContentEquals(receiverKey.publicKey, pin.publicKey())
        assertContentEquals(expected, exchange.digest(request, payment))
        assertFalse(pin.toString().contains(G))
        assertFalse(exchange.toString().contains(G))
    }

    @Test
    fun signedNoritoRecordsPreserveEachTranscriptAndOriginal() {
        fun transfer(original: IrohaPeerWireMessageV1, signature: ByteArray): IrohaPeerSpartanPqMessageV1 {
            val record = IrohaPeerSpartanPqMessageV1(original, signature)
            signature.fill(0)
            val bytes = record.encode()
            val parsed = IrohaPeerSpartanPqMessageV1.decode(bytes, original.canonicalPayload.kind)
            bytes.fill(0)
            parsed.original().fill(0)
            parsed.signature().fill(0)
            assertContentEquals(original.encode(), parsed.original())
            assertContentEquals(record.encode(), parsed.encode())
            assertEquals("IrohaPeerSpartanPqMessageV1([REDACTED])", parsed.toString())
            return parsed
        }
        val first = transfer(request, sign(receiverKey, exchange.digest(request)))
        exchange.verify(first.signature(), first.message)
        val second = transfer(payment, MlDsa65TestVectors.signature("payment"))
        exchange.verify(second.signature(), first.message, second.message)
        val third = transfer(status, sign(receiverKey, exchange.digest(first.message, second.message, status)))
        exchange.verify(third.signature(), first.message, second.message, third.message)

        // Python hashlib, standalone CRC-64/XZ and OpenSSL deterministic ML-DSA-65 for seed 43.
        assertEquals(3_454, second.encode().size)
        assertContentEquals(hex("9cb0f0261deac6068b2ddaa6615217240b24ac351ed5f765f7b1de71897f987d" +
            "5cb9cc0e3e2bc84cfca87dc48783e74b"), MessageDigest.getInstance("SHA-384").digest(second.encode()))
    }

    @Test
    fun maximumPaymentUsesExactBound() {
        val largest = message(
            IrohaPeerPayloadKind.PAYMENT,
            "KWPYPC1\u0000".toByteArray() + byteArrayOf(0, 0, 39, 50, 0, 0, 8, 0) + ByteArray(10_034 + 2_048),
        )
        val signature = sign(payerKey, exchange.digest(request, largest))
        val transport = IrohaPeerSpartanPqMessageV1(largest, signature).encode()
        assertEquals(15_535, IrohaPeerSpartanPqMessageV1.MAX_BYTES)
        assertEquals(IrohaPeerSpartanPqMessageV1.MAX_BYTES, transport.size)
        val decoded = IrohaPeerSpartanPqMessageV1.decode(transport, IrohaPeerPayloadKind.PAYMENT)
        exchange.verify(decoded.signature(), request, decoded.message)
        rejected { IrohaPeerSpartanPqMessageV1.decode(transport + 0.toByte(), IrohaPeerPayloadKind.PAYMENT) }
    }

    @Test
    fun rejectsWrongStepOrNoncanonicalFramingEvenWithRecomputedChecksum() {
        fun read(bytes: ByteArray) = IrohaPeerSpartanPqMessageV1.decode(bytes, IrohaPeerPayloadKind.PAYMENT)
        val signature = sign(payerKey, exchange.digest(request, payment))
        rejected { IrohaPeerSpartanPqMessageV1(payment, signature.copyOf(3_308)) }
        rejected { IrohaPeerSpartanPqMessageV1(payment, signature + 0.toByte()) }
        val bytes = IrohaPeerSpartanPqMessageV1(payment, signature).encode()
        rejected { IrohaPeerSpartanPqMessageV1.decode(bytes, IrohaPeerPayloadKind.REQUEST) }
        rejected { read(payment.encode()) }
        rejected { read(bytes.copyOf(bytes.size - 1)) }
        rejected { read(bytes + 0.toByte()) }
        for (index in listOf(0, 4, 5, 6, 22, 23, 31, 39, bytes.lastIndex)) {
            rejected { read(bytes.changed(index)) }
        }
        val body = bytes.copyOfRange(40, bytes.size)
        rejected { read(bytes.copyOf(40) + 0.toByte() + body) }
        fun frame(payload: ByteArray): ByteArray {
            val header = bytes.copyOf(40)
            val fields = ByteBuffer.wrap(header).order(ByteOrder.LITTLE_ENDIAN)
            fields.putLong(23, payload.size.toLong())
            fields.putLong(31, CRC64.compute(payload))
            return header + payload
        }
        // Nonminimal varints, bad field lengths, inner IPM1 edits and trailing bytes.
        val signatureLength = 1 + payment.byteCount
        rejected { read(frame(byteArrayOf(-26, 0) + body.copyOfRange(1, body.size))) }
        rejected { read(frame(body.copyOf(signatureLength) + byteArrayOf(-19, -103, 0) + signature)) }
        for (index in listOf(0, 1, 6, 7, 9, 12, 85, signatureLength)) {
            rejected { read(frame(body.changed(index))) }
        }
        rejected { read(frame(body + 0.toByte())) }
        // A valid transport checksum is independent of peer authentication.
        val altered = read(frame(body.changed(signatureLength + 2)))
        rejected { exchange.verify(altered.signature(), request, altered.message) }
    }

    private companion object {
        const val G = "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296" +
            "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"
        const val TWO_G = "047cf27b188d034f7e8a52380304b51ac3c08969e277f21b35a60b48fc47669978" +
            "07775510db8ed040293d9ac69f7430dbba7dade63ce982299e04b79d227873d1"

        fun privateKey(seed: Int) = MlDsa65TestVectors.key(seed)

        fun sign(key: MlDsa65TestVectors.Key, bytes: ByteArray): ByteArray = key.sign(bytes)

        fun hex(value: String): ByteArray = value.chunked(2).map { it.toInt(16).toByte() }.toByteArray()

        fun credential(wallet: Int, fill: Int, publicKey: String): ByteArray =
            byteArrayOf(1, 0) + ByteArray(32) { 0x51 } + ByteArray(32) { 0x52 } +
                ByteArray(32) { wallet.toByte() } + ByteArray(32) { (wallet + 1).toByte() } +
                hex(publicKey) + ByteArray(401) { fill.toByte() }

        fun openRequest(credential: ByteArray): IrohaPeerWireMessageV1 {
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
            frame[frame.lastIndex] = 97
            return message(IrohaPeerPayloadKind.REQUEST, frame)
        }

        fun message(kind: IrohaPeerPayloadKind, body: ByteArray) = IrohaPeerWireMessageV1(
            IrohaPeerCanonicalPayload(IrohaPeerPayloadProfile.KAGEMUSHA_SPARTAN_PAYMENT_V3, kind, 3, body),
        )

        fun ByteArray.changed(index: Int) = copyOf().apply { this[index] = (this[index].toInt() xor 1).toByte() }

        fun changedMessage(original: IrohaPeerWireMessageV1, offset: Int) =
            message(original.canonicalPayload.kind, original.canonicalPayload.bytes.changed(offset))

        fun rejected(block: () -> Unit) {
            assertFailsWith<IllegalArgumentException>(block = block)
        }
    }
}
