package org.hyperledger.iroha.sdk.kaigi

import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils

/**
 * One run of a typed call. A later call under the same name has another instance, so a deposit
 * or voucher for one run is worth nothing in the next.
 */
class KaigiCallInstanceV1(
    @JvmField val networkId: NetworkId,
    @JvmField val callId: KaigiInstructionUtils.CallId,
    instance: ByteArray,
) {
    private val hash = markedHash(instance, "instance")

    /** Hash that the ledger gave this run when it was created. */
    fun instance(): ByteArray = hash.copyOf()

    override fun equals(other: Any?): Boolean = other is KaigiCallInstanceV1 &&
        networkId == other.networkId && callId == other.callId && hash.contentEquals(other.hash)

    override fun hashCode(): Int = 31 * callId.hashCode() + hash.contentHashCode()
}

internal fun markedHash(bytes: ByteArray, label: String): ByteArray {
    require(bytes.size == 32 && (bytes[31].toInt() and 1) == 1) {
        "$label must be exactly 32 bytes carrying the Hash marker bit"
    }
    return bytes.copyOf()
}
