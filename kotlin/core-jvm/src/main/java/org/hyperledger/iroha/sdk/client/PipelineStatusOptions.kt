package org.hyperledger.iroha.sdk.client

/**
 * Configuration for polling Torii pipeline status endpoints.
 *
 * Only state-resolved `Applied` proves execution. State-resolved `Rejected` and
 * `Expired` are terminal failures. Queue and cache observations remain progress.
 *
 * [intervalMillis] of zero schedules the next read immediately, without retrying inline.
 * [timeoutMillis] covers both in-flight requests and intervals between them.
 * A null timeout disables this deadline. Zero expires before the first request.
 * [maxAttempts] limits the number of completed observations, including HTTP 404.
 */
class PipelineStatusOptions(
    intervalMillis: Long = 1_000L,
    timeoutMillis: Long? = 30_000L,
    maxAttempts: Int? = null,
    @JvmField val observer: StatusObserver? = null,
) {
    @JvmField val intervalMillis: Long = intervalMillis.also {
        require(it >= 0L) { "intervalMillis must be non-negative" }
    }
    @JvmField val timeoutMillis: Long? = timeoutMillis?.also {
        require(it >= 0L) { "timeoutMillis must be non-negative" }
    }
    @JvmField val maxAttempts: Int? = maxAttempts?.also {
        require(it > 0) { "maxAttempts must be positive" }
    }

    fun interface StatusObserver {
        fun onStatus(statusKind: String, payload: Map<String, Any>, attempt: Int)
    }

    companion object {
        @JvmStatic
        fun resolve(options: PipelineStatusOptions?): PipelineStatusOptions =
            options ?: PipelineStatusOptions()
    }
}
