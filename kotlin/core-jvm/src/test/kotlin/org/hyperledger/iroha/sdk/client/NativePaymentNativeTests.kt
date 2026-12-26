package org.hyperledger.iroha.sdk.client

import java.nio.charset.StandardCharsets
import java.nio.file.Files
import org.hyperledger.iroha.sdk.privacy.PrivacyNativeBridge
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.Test

/** Requires the rebuilt current JNI artifact. No mocked backend or missing-library skip is permitted. */
class NativePaymentNativeTests {
    private fun requireCurrentArtifact() {
        assertTrue(PrivacyNativeBridge.isNativeAvailable(), "rebuilt native payment bridge is required")
        assertEquals(1, NativePaymentNative.revision())
    }

    @Test fun realJniRejectsMalformedInputAndZeroHandlesWithoutDispatch() {
        requireCurrentArtifact()
        val empty = byteArrayOf()
        val invalid = "{}".toByteArray(StandardCharsets.UTF_8)
        assertEquals(-1L, NativePaymentNative.sessionOpen(invalid, invalid, invalid, byteArrayOf(1), empty, ByteArray(32)))
        assertEquals(-1L, NativePaymentNative.sessionOpen(invalid, invalid, invalid, ByteArray(16385), empty, ByteArray(32)))
        assertEquals(-1L, NativePaymentNative.sessionOpen(invalid, invalid, invalid, byteArrayOf(1), empty, ByteArray(31)))
        assertEquals(-1L, NativePaymentNative.receiverOpen(invalid, invalid, invalid, invalid))
        assertEquals(-1L, NativePaymentNative.inboxOpen(ByteArray(8193)))
        assertEquals(-2L, NativePaymentNative.startSubmit(0, invalid))
        assertEquals(-2L, NativePaymentNative.startResume(0, invalid))
        assertEquals(-2L, NativePaymentNative.startRecover(0, invalid))
        assertEquals(-2L, NativePaymentNative.callWait(0))
        assertEquals(-2, NativePaymentNative.callCancel(0))
        assertEquals(-2L, NativePaymentNative.operationId(0))
        assertEquals(-2L, NativePaymentNative.outcomeInfo(0))
    }

    @Test fun realJniTypedHandlesCannotBecomeReceiptsOrDisappearThroughWrongClose() {
        requireCurrentArtifact()
        val directory = Files.createTempDirectory("iroha-native-payment-jni")
        val options = JsonEncoder.encode(mapOf("path" to directory.resolve("inbox").toString(),
            "allocation_budget_bytes" to 8192, "account_chain_discriminant" to 753))
            .toByteArray(StandardCharsets.UTF_8)
        var inbox = 0L
        try {
            inbox = NativePaymentNative.inboxOpen(options)
            assertTrue(inbox > 0)
            assertEquals(-2, NativePaymentNative.close(inbox, 4))
            assertEquals(-1, NativePaymentNative.close(inbox, 256))
            assertEquals(-2L, NativePaymentNative.operationCreate(inbox, byteArrayOf(1), byteArrayOf(1)))
            assertEquals(-2L, NativePaymentNative.outcomeReceipt(inbox))
            assertEquals(-2L, NativePaymentNative.receiptBytes(inbox, 0))
            assertEquals(-2L, NativePaymentNative.receiverVerifyNext(inbox, byteArrayOf(1)))
            assertEquals(-2L, NativePaymentNative.receiverReceipt(inbox, byteArrayOf(1)))
            val bytesFailure = assertThrows(NativePaymentException::class.java) { NativePaymentNative.bytesRead(inbox) }
            assertEquals(-2, bytesFailure.code)
            val customer = "customer".toByteArray(StandardCharsets.UTF_8)
            val destination = "asset".toByteArray(StandardCharsets.UTF_8)
            assertEquals(-2, NativePaymentNative.inboxCredit(inbox, inbox, customer, destination))
            assertEquals(-2L, NativePaymentNative.inboxNotification(inbox, inbox, customer, destination))
            assertEquals(-2, NativePaymentNative.inboxAcknowledge(inbox, inbox, customer, destination))
            // Exercise exact current return exports without accepting an informational
            // projection or a forged raw integer as successful payment authority.
            val expiry = "18446744073709551615".toByteArray(StandardCharsets.US_ASCII)
            val fees = "{}".toByteArray(StandardCharsets.UTF_8)
            assertEquals(-2L, NativePaymentNative.fullReturnCreate(inbox, inbox, expiry, fees))
            assertEquals(-2L, NativePaymentNative.operationReturnTerms(inbox))
            assertEquals(-2L, NativePaymentNative.outcomeLinkedReturn(inbox))
            assertEquals(-2L, NativePaymentNative.linkedReturnOriginal(inbox))
            assertEquals(-2L, NativePaymentNative.linkedReturnReverse(inbox))
            assertEquals(-2L, NativePaymentNative.linkedReturnLink(inbox))
            assertEquals(-2L, NativePaymentNative.fullReturnVerify(inbox, inbox, expiry, fees))
            assertEquals(-2, NativePaymentNative.close(inbox, 8))
            assertEquals(-1L, NativePaymentNative.fullReturnCreate(0, 0, ByteArray(21) { 49 }, fees))
            assertEquals(-1L, NativePaymentNative.fullReturnVerify(0, 0, expiry, ByteArray(1024 * 1024 + 1)))
            assertEquals(0, NativePaymentNative.close(inbox, 5))
            assertEquals(-2, NativePaymentNative.close(inbox, 5))
            val prior = inbox
            inbox = NativePaymentNative.inboxOpen(options)
            assertTrue(inbox > prior, "closed handles are never reused")
            assertEquals(-2L, NativePaymentNative.outcomeReceipt(prior))
        } finally {
            if (inbox > 0) NativePaymentNative.close(inbox, 5)
            directory.toFile().deleteRecursively()
        }
    }
}
