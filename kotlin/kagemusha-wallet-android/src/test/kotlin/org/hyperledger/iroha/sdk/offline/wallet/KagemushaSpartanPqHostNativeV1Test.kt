// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
package org.hyperledger.iroha.sdk.offline.wallet

import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.crypto.NativeSignerBridge
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test

/** Exercise the actual JNI symbol. Rejection must precede owner lookup and produce no review. */
@Tag("host-native")
class KagemushaSpartanPqHostNativeV1Test {
    @Test
    fun missingEndorsementsAndAmbiguousTransfersAreRejectedBeforeOwnerLookup() {
        assertTrue(NativeSignerBridge.isNativeAvailable())
        val id = ByteArray(32) { 1 }
        val empty = byteArrayOf()
        val signature = ByteArray(3309)
        val payment = byteArrayOf(1)
        fun rejected(kind: Int, requestSignature: ByteArray, requestId: ByteArray, original: ByteArray, endorsement: ByteArray) {
            val response = assertNotNull(NativeSpartanBridge.preparePq(
                0, id, kind, id, ByteArray(1952),
                ByteArray(596), ByteArray(1952), signature,
                ByteArray(596), ByteArray(1952), signature,
                byteArrayOf(1), requestSignature, requestId, original, endorsement,
            ))
            assertEquals(-1, response.status)
            assertEquals(0L, response.sequenceLow)
            assertEquals(0L, response.sequenceHigh)
            assertTrue(response.bytes().isEmpty())
        }
        rejected(3, empty, empty, empty, empty)
        rejected(3, signature, id, payment, signature)
        rejected(4, signature, id, payment, empty)
        rejected(4, signature, empty, payment, signature)
        rejected(4, signature, id, empty, signature)
        rejected(0, signature, empty, empty, empty)
        val refusal = assertNotNull(NativeSpartanBridge.verifyPqPayment(0, id, 3, id, payment, payment, ByteArray(595)))
        assertEquals(-1, refusal.status)
        assertTrue(refusal.bytes().isEmpty())
        for (kind in listOf(3, 4)) {
            // Properly shaped inputs route to the owner registry. Zero is never a valid runtime handle.
            val offered = assertNotNull(NativeSpartanBridge.preparePq(
                0, id, kind, id, ByteArray(1952),
                ByteArray(596), ByteArray(1952), signature,
                ByteArray(596), ByteArray(1952), signature,
                payment, signature, if (kind == 4) id else empty,
                if (kind == 4) payment else empty, if (kind == 4) signature else empty,
            ))
            assertEquals(-4, offered.status)
            val origin = assertNotNull(NativeSpartanBridge.verifyPqPayment(0, id, kind, id, payment, payment, ByteArray(596)))
            assertEquals(-4, origin.status)
        }
    }
}
