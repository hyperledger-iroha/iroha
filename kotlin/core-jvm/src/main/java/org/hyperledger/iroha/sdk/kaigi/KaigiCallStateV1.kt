package org.hyperledger.iroha.sdk.kaigi

import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiAuthorizationScalarV1
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiWirePayloadEncoderV1

/**
 * Certified state of one account in one private call.
 *
 * [subjectId] is the account's original identity, which stays the same across rekeys. The host's
 * sequence is zero and its commitment is the one stored at creation. A participant has a
 * commitment only while joined. Unsigned values use the signed carrier of the same width.
 */
class KaigiCallStateV1 @JvmOverloads constructor(
    @JvmField val networkId: NetworkId,
    @JvmField val callId: KaigiInstructionUtils.CallId,
    @JvmField val hostId: String,
    @JvmField val subjectId: String,
    @JvmField val participationSequence: Long,
    authorizationRoot: ByteArray,
    @JvmField val segmentIndex: Int,
    @JvmField val activeCommitment: KaigiAuthorizationScalarV1? = null,
) {
    private val root = markedHash(authorizationRoot, "authorizationRoot")

    /** Whether this state belongs to the original host. */
    @JvmField
    val isHost: Boolean =
        KaigiWirePayloadEncoderV1.account(hostId).contentEquals(KaigiWirePayloadEncoderV1.account(subjectId))

    /**
     * Digest that the host's end and usage proofs bind: the current roster root of a baseline
     * call, or the constant instance hash of a typed call. Torii reports either one as
     * `roster_root_hex`.
     */
    fun authorizationRoot(): ByteArray = root.copyOf()

    override fun equals(other: Any?): Boolean = other is KaigiCallStateV1 &&
        networkId == other.networkId && callId == other.callId && hostId == other.hostId &&
        subjectId == other.subjectId && participationSequence == other.participationSequence &&
        root.contentEquals(other.root) && segmentIndex == other.segmentIndex &&
        activeCommitment == other.activeCommitment

    override fun hashCode(): Int =
        listOf(callId, subjectId, participationSequence, root.contentHashCode(), segmentIndex).hashCode()

    companion object {
        /**
         * Read the `/v1/kaigi/calls/{call_id}/participation` response of an active private call.
         *
         * The ledger names the host only to its participants, so a first join passes the [hostId]
         * from the invitation.
         */
        @JvmStatic
        @JvmOverloads
        fun fromParticipation(networkId: NetworkId, participation: String, hostId: String? = null): KaigiCallStateV1 {
            val fields = KaigiAnswerV1("participation", participation)
            if (fields.text("privacy_mode") != "private" || fields.text("status") != "active") {
                throw invalidStatement("private proofs need an active private call")
            }
            val named = fields.optional("host_account_id") as? String
            val host = named ?: hostId
                ?: throw invalidStatement("hostId is required until the account has joined")
            if (named != null && hostId != null && !fields.names("host_account_id", KaigiWirePayloadEncoderV1.account(hostId))) {
                throw invalidStatement("hostId differs from the certified host")
            }
            return fields.read {
                KaigiCallStateV1(
                    networkId,
                    callId(),
                    host,
                    text("original_account_id"),
                    unsigned("sequence", 64),
                    hex32("roster_root_hex"),
                    unsigned("segments_recorded", 32).toInt(),
                    optional("active_commitment_hex")?.let {
                        KaigiAuthorizationScalarV1.fromArgument(text("active_commitment_hex"))
                    },
                )
            }
        }
    }
}
