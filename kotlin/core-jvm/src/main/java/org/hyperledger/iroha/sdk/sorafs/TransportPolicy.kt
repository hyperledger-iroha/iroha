package org.hyperledger.iroha.sdk.sorafs

/**
 * Transport policy carried by a gateway fetch request.
 *
 * The enum mirrors `iroha_service_model::soranet::TransportPolicy`. The gateway client in this
 * SDK has no SoraNet transport.
 */
enum class TransportPolicy(val label: String) {
    /**
     * Prefer providers that advertise SoraNet support and allow direct transport. This SDK's
     * gateway client always sends these requests over direct HTTPS.
     */
    SORANET_FIRST("soranet-first"),
    /** Require an established SoraNet route. The gateway client refuses these requests unsent. */
    SORANET_STRICT("soranet-strict"),
    /** Use direct transport only. */
    DIRECT_ONLY("direct-only");

    companion object {
        /**
         * Parse one exact canonical V1 policy label. Returns `null` when the input does not match a
         * known policy byte-for-byte.
         */
        @JvmStatic
        fun fromLabel(raw: String?): TransportPolicy? {
            return when (raw) {
                "soranet-first" -> SORANET_FIRST
                "soranet-strict" -> SORANET_STRICT
                "direct-only" -> DIRECT_ONLY
                else -> null
            }
        }
    }
}
