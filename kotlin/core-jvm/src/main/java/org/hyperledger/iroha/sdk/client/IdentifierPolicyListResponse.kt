package org.hyperledger.iroha.sdk.client

import java.util.Collections

/** Immutable response wrapper for `GET /v1/identifier-policies`. */
class IdentifierPolicyListResponse(
    @JvmField val total: Long,
    items: List<IdentifierPolicySummary>,
) {
    @JvmField
    val items: List<IdentifierPolicySummary> = Collections.unmodifiableList(ArrayList(items))
}
