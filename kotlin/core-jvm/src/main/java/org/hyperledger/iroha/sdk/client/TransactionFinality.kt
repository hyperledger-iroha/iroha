package org.hyperledger.iroha.sdk.client

/** Canonical transaction-execution finality checks shared by high-level SDK facades. */
object TransactionFinality {
    /**
     * Require the authoritative global, state-resolved `Applied` envelope for [hashHex].
     */
    @JvmStatic
    fun requireApplied(payload: Map<String, Any>, hashHex: String) {
        appliedSnapshot(payload, hashHex)
    }

    /** A custom waiter can reuse its map. Check and publish the same owned observation. */
    internal fun appliedSnapshot(payload: Map<String, Any>?, hashHex: String): Map<String, Any> {
        val snapshot = PipelineStatusExtractor.normalizeGlobalStatus(payload, hashHex)
        val status = snapshot["status"] as Map<*, *>
        check(status["kind"] == "Applied" && snapshot["resolved_from"] == "state") {
            "Transaction did not reach exact Applied execution finality"
        }
        return snapshot
    }
}
