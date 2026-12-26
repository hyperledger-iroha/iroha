package org.hyperledger.iroha.sdk.kaigi

/**
 * Retry signal: the proof was valid, but the call state it binds has changed.
 *
 * Read the call state again and build a new instruction.
 */
enum class KaigiStaleStateV1(@JvmField val rejection: String) {
    ROSTER_ROOT("roster root differs from authenticated call state"),
    USAGE_CONTEXT("Kaigi usage differs from authenticated call, host, root, segment or billed tuple");

    companion object {
        /** The stale state named by a transaction rejection, or null for any other refusal. */
        @JvmStatic
        fun fromRejection(rejection: String): KaigiStaleStateV1? =
            values().firstOrNull { rejection.contains(it.rejection) }

        /** The stale state named by the message of a submission failure or of one of its causes. */
        @JvmStatic
        fun fromRejection(failure: Throwable): KaigiStaleStateV1? =
            generateSequence(failure) { it.cause }.take(MAX_CAUSES)
                .firstNotNullOfOrNull { cause -> cause.message?.let { fromRejection(it) } }

        private const val MAX_CAUSES = 16
    }
}
