// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0
package org.hyperledger.iroha.sdk.release

import android.os.Bundle
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

/** Exercise runner selection without loading JNI, writing evidence or contacting Taira. */
class TairaQualificationArgumentsTest {
    private fun inputs(tests: List<String>) = Bundle().apply {
        putString("listener", TairaQualificationArguments.LISTENER)
        putString("class", tests.joinToString(",") { it.replace('/', '#') })
        putString("irohaEvidenceRunId", "a".repeat(64))
        putString("irohaExpectedBridgeAbiVersion", "34")
        putString("irohaExpectedNativeSignerContractRevision", "7")
    }

    @Test fun managedRequiresAllReviewedInputsAndRefusesLiveWire() {
        val bundle = inputs(TairaQualificationArguments.MANAGED_TESTS)
        val parsed = TairaQualificationArguments.parse(bundle)
        assertEquals("managed-native", parsed.kind)
        assertEquals("a".repeat(64), parsed.runId)
        assertEquals(34, parsed.expectedBridgeAbiVersion)
        assertEquals(7, parsed.expectedNativeSignerContractRevision)
        for (key in bundle.keySet()) {
            val incomplete = Bundle(bundle).apply { remove(key) }
            assertThrows(IllegalStateException::class.java) {
                TairaQualificationArguments.parse(incomplete)
            }
        }
        bundle.putString("irohaLiveWire", "1")
        assertThrows(IllegalStateException::class.java) { TairaQualificationArguments.parse(bundle) }
    }

    @Test fun wireRequiresExactOptInAndMatchingSelectors() {
        val bundle = inputs(TairaQualificationArguments.WIRE_TESTS)
        assertThrows(IllegalStateException::class.java) { TairaQualificationArguments.parse(bundle) }
        bundle.putString("irohaLiveWire", "true")
        assertThrows(IllegalStateException::class.java) { TairaQualificationArguments.parse(bundle) }
        bundle.putString("irohaLiveWire", "1")
        assertEquals("native-ledger-wire", TairaQualificationArguments.parse(bundle).kind)
        bundle.putString("class", listOf(
            TairaQualificationArguments.MANAGED_TESTS.first(),
            TairaQualificationArguments.WIRE_TESTS.last(),
        ).joinToString(","))
        assertThrows(IllegalStateException::class.java) { TairaQualificationArguments.parse(bundle) }
    }
}
