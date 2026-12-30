package org.hyperledger.iroha.sdk.multisig

import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.AccountAddressErrorCode
import org.hyperledger.iroha.sdk.address.AccountAddressException
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload
import org.hyperledger.iroha.sdk.address.compareMultisigMemberKeys
import org.hyperledger.iroha.sdk.address.encodePublicKeyMultihash

/** The registration policy and transaction lifetime. Members are ordered by algorithm and key. */
class MultisigSpec(
    policy: MultisigPolicyPayload,
    @JvmField val transactionTtlMs: Long,
) {
    /** The policy in the same member order used by bundle indices and the account ID. */
    @JvmField val policy: MultisigPolicyPayload

    /** The account controlled by [policy]. Its identity is independent of the transaction TTL. */
    @JvmField val accountAddress: AccountAddress

    init {
        require(transactionTtlMs > 0) { "transactionTtlMs must be greater than zero" }
        require(policy.members.size in 1..0xFFFF) { "a policy requires 1 to 65535 members" }
        this.policy = MultisigPolicyPayload.of(
            policy.version, policy.threshold, policy.members.sortedWith(::compareMultisigMemberKeys),
        )
        accountAddress = try {
            AccountAddress.fromMultisigPolicy(this.policy)
        } catch (error: AccountAddressException) {
            if (error.code == AccountAddressErrorCode.NATIVE_BRIDGE_UNAVAILABLE) throw error
            throw IllegalArgumentException("Invalid multisig policy: ${error.message}", error)
        }
    }

    fun previewProposalExpiry(requestedTtlMs: Long?, nowMs: Long): MultisigProposalTtlPreview {
        val normalizedNow = maxOf(0L, nowMs)
        val cap = transactionTtlMs
        val requested = if (requestedTtlMs == null) cap else {
            require(requestedTtlMs > 0) { "requestedTtlMs must be greater than zero" }
            requestedTtlMs
        }
        val wasCapped = requested > cap
        val effective = if (wasCapped) cap else requested
        val expiresAt = safeExpiry(normalizedNow, effective)
        return MultisigProposalTtlPreview(effective, cap, expiresAt, wasCapped)
    }

    fun enforceProposalTtl(requestedTtlMs: Long?, nowMs: Long): MultisigProposalTtlPreview {
        if (requestedTtlMs != null && requestedTtlMs > transactionTtlMs) {
            throw IllegalArgumentException(
                "Requested multisig TTL $requestedTtlMs ms exceeds the policy cap " +
                    "$transactionTtlMs ms; choose a value at or below the cap."
            )
        }
        return previewProposalExpiry(requestedTtlMs, nowMs)
    }

    /** Encode the exact MultisigSpec JSON accepted by the executor. */
    @JvmOverloads
    fun toJson(prettyPrinted: Boolean = false): String {
        val newline = if (prettyPrinted) "\n" else ""
        val indent = if (prettyPrinted) "  " else ""
        return buildString {
            append("{").append(newline)
            append(indent).append("\"policy\": {").append(newline)
            append(indent.repeat(2)).append("\"version\": ").append(policy.version).append(",").append(newline)
            append(indent.repeat(2)).append("\"threshold\": ").append(policy.threshold).append(",").append(newline)
            append(indent.repeat(2)).append("\"members\": [").append(newline)
            policy.members.forEachIndexed { index, member ->
                if (index > 0) append(",").append(newline)
                // The multihash contains only hexadecimal digits.
                append(indent.repeat(3)).append("{\"public_key\": \"")
                    .append(encodePublicKeyMultihash(member.curveId, member.publicKey))
                    .append("\", \"weight\": ").append(member.weight).append("}")
            }
            append(newline).append(indent.repeat(2)).append("]").append(newline)
            append(indent).append("},").append(newline)
            append(indent).append("\"transaction_ttl_ms\": ").append(transactionTtlMs).append(newline)
            append("}")
        }
    }

    override fun equals(other: Any?): Boolean =
        other is MultisigSpec && transactionTtlMs == other.transactionTtlMs &&
            accountAddress.canonicalBytes.contentEquals(other.accountAddress.canonicalBytes)

    override fun hashCode(): Int = 31 * accountAddress.canonicalBytes.contentHashCode() + transactionTtlMs.hashCode()
}

private fun safeExpiry(nowMs: Long, ttlMs: Long): Long =
    try {
        Math.addExact(nowMs, ttlMs)
    } catch (_: ArithmeticException) {
        Long.MAX_VALUE
    }
