package org.hyperledger.iroha.sdk.kaigi

import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiWirePayloadEncoderV1

/** The canonical public statement of one private action. */
class KaigiStatementV1 private constructor(private val bytes: ByteArray) {
    /** Canonical Norito frame that proving and verification take. */
    fun frame(): ByteArray = bytes.copyOf()

    override fun equals(other: Any?): Boolean = other is KaigiStatementV1 && bytes.contentEquals(other.bytes)
    override fun hashCode(): Int = bytes.contentHashCode()

    companion object {
        /** State the creation of a call with an empty roster. */
        @JvmStatic
        fun hostCreate(networkId: NetworkId, callId: KaigiInstructionUtils.CallId, hostId: String): KaigiStatementV1 =
            KaigiStatementV1(KaigiWirePayloadEncoderV1.encodeStatement(networkId, callId, hostId, 0))

        /** State a join at the next certified participation sequence. */
        @JvmStatic
        fun join(state: KaigiCallStateV1): KaigiStatementV1 {
            if (state.activeCommitment != null) throw invalidStatement("this account already takes part in the call")
            return of(state, 1, subject(state), sequence(state))
        }

        /** State a leave of the current participation. */
        @JvmStatic
        fun leave(state: KaigiCallStateV1): KaigiStatementV1 {
            val stored = state.activeCommitment
                ?: throw invalidStatement("this account does not take part in the call")
            return of(state, 2, subject(state), sequence(state), stored.toLeBytes())
        }

        /** State the end of a call by its host. */
        @JvmStatic
        fun hostEnd(state: KaigiCallStateV1): KaigiStatementV1 =
            of(state, 3, state.authorizationRoot(), hostCommitment(state))

        /** State the next usage segment recorded by the host. */
        @JvmStatic
        fun usage(state: KaigiCallStateV1, durationMs: Long, billedGas: Long): KaigiStatementV1 = of(
            state, 4,
            state.authorizationRoot(),
            KaigiWirePayloadEncoderV1.uint(state.segmentIndex.toLong() and 0xffff_ffffL, 32),
            KaigiWirePayloadEncoderV1.uint(durationMs, 64),
            KaigiWirePayloadEncoderV1.uint(billedGas, 64),
            hostCommitment(state),
        )

        private fun of(state: KaigiCallStateV1, tag: Int, vararg fields: ByteArray): KaigiStatementV1 =
            KaigiStatementV1(
                KaigiWirePayloadEncoderV1.encodeStatement(state.networkId, state.callId, state.hostId, tag, *fields),
            )

        private fun subject(state: KaigiCallStateV1): ByteArray = KaigiWirePayloadEncoderV1.account(state.subjectId)

        private fun sequence(state: KaigiCallStateV1): ByteArray =
            KaigiWirePayloadEncoderV1.uint(state.participationSequence, 64)

        private fun hostCommitment(state: KaigiCallStateV1): ByteArray {
            if (!state.isHost) throw invalidStatement("only the host ends a call or records its usage")
            return state.activeCommitment?.toLeBytes()
                ?: throw invalidStatement("host state lacks the commitment stored at creation")
        }
    }
}
