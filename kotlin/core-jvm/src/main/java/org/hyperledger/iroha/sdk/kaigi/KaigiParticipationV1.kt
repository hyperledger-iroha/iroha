package org.hyperledger.iroha.sdk.kaigi

import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils

/**
 * An account's own standing in one call, read from one committed state.
 *
 * `HttpClientTransport.getKaigiCallParticipation` returns it for the account that signs the read.
 * When [KaigiStaleStateV1] recognizes a rejection, read it again and build a new instruction.
 */
class KaigiParticipationV1 private constructor(private val networkId: NetworkId, private val response: String) {
    /** Call that this standing belongs to. */
    @JvmField val callId: KaigiInstructionUtils.CallId

    /** The account's original identity, which stays the same across rekeys. */
    @JvmField val originalAccountId: String

    /** `active`, `expired` or `ended`. */
    @JvmField val status: String

    /** Whether the account is the host. */
    @JvmField val isHost: Boolean

    /** Whether the account is the host or joined, and the call is live. */
    @JvmField val isActive: Boolean

    /** Whether the room policy lets the account try to join now. */
    @JvmField val admissionGranted: Boolean

    /** The account's own open deposit in a typed call. */
    @JvmField val deposit: KaigiDepositV1?

    private val instance: KaigiCallInstanceV1?

    init {
        val answer = KaigiAnswerV1("participation", response)
        callId = answer.read { callId() }
        originalAccountId = answer.text("original_account_id")
        status = answer.status()
        isHost = answer.flag("is_host")
        isActive = answer.flag("active")
        admissionGranted = answer.flag("admission_granted")
        deposit = KaigiDepositV1.of(answer)
        instance = answer.instance(networkId)
    }

    /**
     * State that join, leave, end and usage of an active private call bind.
     *
     * The ledger names the host only to its participants, so a first join passes the [hostId]
     * from the invitation.
     */
    @JvmOverloads
    fun callState(hostId: String? = null): KaigiCallStateV1 =
        KaigiCallStateV1.fromParticipation(networkId, response, hostId)

    /** The run of a typed call that deposits, vouchers and claims name. */
    fun callInstance(): KaigiCallInstanceV1 = requireTyped(instance)

    internal companion object {
        /** Accept only the standing in [callId] of the account with the canonical payload [originalAccount]. */
        fun of(
            networkId: NetworkId, callId: KaigiInstructionUtils.CallId, originalAccount: ByteArray, response: String,
        ): KaigiParticipationV1 {
            val participation = KaigiParticipationV1(networkId, response)
            if (participation.callId != callId) throw invalidStatement("the participation belongs to another call")
            if (!KaigiAnswerV1("participation", response).names("original_account_id", originalAccount)) {
                val named = participation.originalAccountId
                throw KaigiProofExceptionV1(
                    KaigiProofErrorCodeV1.INVALID_STATEMENT,
                    "the call knows this member as $named; " +
                        "pass it as the original account if it is a former ID of yours",
                    named,
                )
            }
            return participation
        }
    }
}
