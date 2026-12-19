package org.hyperledger.iroha.sdk.client

import java.math.BigInteger
import java.util.Collections
import java.util.LinkedHashMap
import java.util.Optional
import org.hyperledger.iroha.sdk.json.Json
import org.hyperledger.iroha.sdk.json.JsonObject
import org.hyperledger.iroha.sdk.json.JsonString

/** Helpers for validating Torii's metadata-only public pipeline status. */
internal object PipelineStatusExtractor {
    private val STATUS_KINDS =
        setOf("Queued", "Approved", "Committed", "Applied", "Rejected", "Expired")
    private val ROOT_FIELDS = setOf("hash", "status", "scope", "resolved_from")
    private val STATUS_FIELDS = setOf("kind", "block_height")
    private const val NOT_FOUND = "pipeline_transaction_status_not_found"
    private const val NOT_FOUND_MAX_BYTES = 4096

    /** Match the exact scoped absence and any rejection code supplied by the transport. */
    fun isGlobalStatusMiss(body: ByteArray, expectedHash: String, rejectCodes: List<String>?): Boolean {
        if (rejectCodes != null && rejectCodes.singleOrNull() != NOT_FOUND) return false
        if (body.size !in 1..NOT_FOUND_MAX_BYTES) return false
        val envelope = try {
            Json.parse(body) as? JsonObject ?: return false
        } catch (_: IllegalArgumentException) {
            return false
        }
        val details = envelope["details"] as? JsonObject ?: return false
        val lookup = details[NOT_FOUND] as? JsonObject ?: return false
        return envelope.size == 3 && envelope["code"] == JsonString(NOT_FOUND) &&
            envelope["message"] is JsonString && details.size == 1 && lookup.size == 2 &&
            lookup["hash"] == JsonString(expectedHash) && lookup["scope"] == JsonString("global")
    }

    /** Return the canonical top-level status kind, if present. */
    @JvmStatic
    fun extractStatusKind(payload: Any?): Optional<String> {
        if (payload !is Map<*, *>) {
            return Optional.empty()
        }
        val status = payload["status"] as? Map<*, *> ?: return Optional.empty()
        val kind = status["kind"] as? String ?: return Optional.empty()
        return if (kind in STATUS_KINDS) Optional.of(kind) else Optional.empty()
    }

    /** Validate public status metadata. Only state-resolved Applied requires a height. */
    @JvmStatic
    fun normalizePublicStatus(payload: Map<String, Any>?): Map<String, Any> {
        checkNotNull(payload) { "Pipeline status response must not be empty" }
        val rootKeys = payload.keys.toSet()
        check(rootKeys == ROOT_FIELDS) {
            val extras = (rootKeys - ROOT_FIELDS).sorted()
            val missing = (ROOT_FIELDS - rootKeys).sorted()
            when {
                extras.isNotEmpty() ->
                    "Pipeline status contains retired or unsupported fields: ${extras.joinToString(", ")}"
                else -> "Pipeline status is missing required fields: ${missing.joinToString(", ")}"
            }
        }
        val hash = payload["hash"] as? String
            ?: error("Pipeline status hash is missing or malformed")
        check(hash.matches(Regex("[0-9a-f]{63}[13579bdf]"))) {
            "Pipeline status hash must be an exact lowercase marked 32-byte hash"
        }
        val rawStatus = payload["status"] as? Map<*, *>
            ?: error("Pipeline status kind is missing or unsupported")
        val statusKeys = rawStatus.keys.map {
            it as? String ?: error("Pipeline status field names must be strings")
        }.toSet()
        check("kind" in statusKeys && statusKeys.all { it in STATUS_FIELDS }) {
            "Pipeline status contains retired, unsupported, or missing status fields"
        }
        val kind = rawStatus["kind"] as? String
            ?: error("Pipeline status kind is missing or unsupported")
        check(kind in STATUS_KINDS) { "Pipeline status kind is missing or unsupported" }
        val normalizedStatus = LinkedHashMap<String, Any>()
        normalizedStatus["kind"] = kind
        if ("block_height" in statusKeys) {
            val blockHeight = rawStatus["block_height"]
            check(hasPositiveBlockHeight(blockHeight)) {
                "Pipeline status block height must be a positive integer"
            }
            normalizedStatus["block_height"] = checkNotNull(blockHeight)
        }
        val scope = payload["scope"] as? String
            ?: error("Pipeline status scope is missing")
        check(scope in setOf("local", "global")) {
            "Pipeline status has an unsupported scope"
        }
        val resolvedFrom = payload["resolved_from"] as? String
            ?: error("Pipeline status resolution source is missing")
        check(resolvedFrom in setOf("queue", "cache", "state")) {
            "Pipeline status has an unsupported resolution source"
        }
        if (kind == "Applied" && resolvedFrom == "state") {
            check("block_height" in normalizedStatus) {
                "State-resolved Applied pipeline status must have a positive block height"
            }
        }
        val normalized = LinkedHashMap<String, Any>()
        normalized["hash"] = hash
        normalized["status"] = Collections.unmodifiableMap(normalizedStatus)
        normalized["scope"] = scope
        normalized["resolved_from"] = resolvedFrom
        return Collections.unmodifiableMap(normalized)
    }

    /** Validate one exact global status observation and return its canonical kind. */
    @JvmStatic
    fun requireAuthoritativeStatus(payload: Map<String, Any>?, expectedHash: String): String {
        val normalized = normalizeGlobalStatus(payload, expectedHash)
        val status = normalized["status"] as Map<*, *>
        return status["kind"] as String
    }

    /** Return a bound, immutable observation for classification and receipt construction. */
    fun normalizeGlobalStatus(payload: Map<String, Any>?, expectedHash: String): Map<String, Any> {
        check(expectedHash.matches(Regex("[0-9a-f]{63}[13579bdf]"))) {
            "Requested transaction hash must be an exact lowercase marked 32-byte hash"
        }
        val normalized = normalizePublicStatus(payload)
        check(normalized["hash"] == expectedHash) {
            "Pipeline status hash does not match the requested transaction hash"
        }
        check(normalized["scope"] == "global") { "Pipeline status must use global scope" }
        return normalized
    }

    // Torii emits a u64. JsonParser preserves integral tokens as Long or BigInteger.
    private fun hasPositiveBlockHeight(value: Any?): Boolean = when (value) {
        is Byte, is Short, is Int, is Long -> (value as Number).toLong() > 0
        is BigInteger -> value.signum() > 0 && value.bitLength() <= 64
        else -> false
    }
}
