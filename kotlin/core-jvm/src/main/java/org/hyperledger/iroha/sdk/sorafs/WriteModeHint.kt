package org.hyperledger.iroha.sdk.sorafs

/**
 * Mirrors `iroha_service_model::soranet::WriteModeHint`.
 *
 * The labels match the `write_mode` values accepted by the Rust orchestrator.
 */
enum class WriteModeHint(val label: String) {
    /** Default behaviour for read/replication workloads. */
    READ_ONLY("read-only"),
    /** Require an established SoraNet route. The gateway client refuses these requests unsent. */
    UPLOAD_PQ_ONLY("upload-pq-only");

    companion object {
        /**
         * Parse one exact canonical V1 label. Returns `null` for every alias or unknown value.
         */
        @JvmStatic
        fun fromLabel(raw: String?): WriteModeHint? {
            return when (raw) {
                "read-only" -> READ_ONLY
                "upload-pq-only" -> UPLOAD_PQ_ONLY
                else -> null
            }
        }
    }
}
