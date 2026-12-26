package org.hyperledger.iroha.sdk.sorafs

/**
 * Staged preference over the post-quantum capabilities that providers advertise.
 *
 * This mirrors `iroha_service_model::soranet::AnonymityPolicy`. The labels establish neither
 * anonymity nor a SoraNet route, and they never prohibit direct transport. Use
 * [TransportPolicy.SORANET_STRICT] to prohibit it.
 */
enum class AnonymityPolicy(val label: String) {
    /** Prefer at least one provider that advertises a PQ-capable guard. */
    ANON_GUARD_PQ("anon-guard-pq"),
    /** Prefer PQ support on a majority of the selected SoraNet providers. */
    ANON_MAJORITY_PQ("anon-majority-pq"),
    /** Prefer providers that advertise strict PQ support. Transport policy controls fallback. */
    ANON_STRICT_PQ("anon-strict-pq");

    companion object {
        /**
         * Parse one exact canonical V1 policy label. Returns `null` for every alias or unknown
         * value.
         */
        @JvmStatic
        fun fromLabel(raw: String?): AnonymityPolicy? {
            return when (raw) {
                "anon-guard-pq" -> ANON_GUARD_PQ
                "anon-majority-pq" -> ANON_MAJORITY_PQ
                "anon-strict-pq" -> ANON_STRICT_PQ
                else -> null
            }
        }
    }
}
