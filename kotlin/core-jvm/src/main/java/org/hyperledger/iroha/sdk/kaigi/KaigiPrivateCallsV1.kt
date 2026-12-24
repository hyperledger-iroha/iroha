package org.hyperledger.iroha.sdk.kaigi

import java.util.Base64
import org.hyperledger.iroha.sdk.core.model.JsonValue
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.CreateKaigiInstruction
import org.hyperledger.iroha.sdk.core.model.instructions.EndKaigiInstruction
import org.hyperledger.iroha.sdk.core.model.instructions.JoinKaigiInstruction
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils
import org.hyperledger.iroha.sdk.core.model.instructions.LeaveKaigiInstruction
import org.hyperledger.iroha.sdk.core.model.instructions.RecordKaigiUsageInstruction
import org.hyperledger.iroha.sdk.core.util.HashLiteral

/**
 * One builder per private action. Each proves the action from certified call state, verifies the
 * proof locally and returns the finished instruction.
 *
 * When the ledger rejects an instruction with a [KaigiStaleStateV1], read the state again and
 * build a new one.
 */
object KaigiPrivateCallsV1 {
    /** Create a private call hosted by [hostId]. */
    @JvmStatic
    @JvmOverloads
    fun create(
        networkId: NetworkId,
        callId: KaigiInstructionUtils.CallId,
        hostId: String,
        blinding: KaigiBlindingV1,
        title: String? = null,
        description: String? = null,
        maxParticipants: Int? = null,
        gasRatePerMinute: Long = 0,
        metadata: Map<String, JsonValue> = emptyMap(),
        scheduledStartMs: Long? = null,
        roomPolicy: KaigiInstructionUtils.RoomPolicy = KaigiInstructionUtils.RoomPolicy("Authenticated", null),
        relayManifest: KaigiInstructionUtils.RelayManifest? = null,
    ): CreateKaigiInstruction = create(
        KaigiProofsV1.prove(KaigiStatementV1.hostCreate(networkId, callId, hostId), blinding),
        callId, hostId, title, description, maxParticipants, gasRatePerMinute, metadata,
        scheduledStartMs, roomPolicy, relayManifest,
    )

    /** Join the call. [participant] is the signing account, by default the subject. */
    @JvmStatic
    @JvmOverloads
    fun join(
        state: KaigiCallStateV1,
        blinding: KaigiBlindingV1,
        participant: String = state.subjectId,
    ): JoinKaigiInstruction =
        join(KaigiProofsV1.prove(KaigiStatementV1.join(state), blinding), state, participant)

    /**
     * Leave the call with the opening that joined it. [participant] is the signing account, by
     * default the subject. After a rekey it is the successor account.
     */
    @JvmStatic
    @JvmOverloads
    fun leave(
        state: KaigiCallStateV1,
        blinding: KaigiBlindingV1,
        participant: String = state.subjectId,
    ): LeaveKaigiInstruction =
        leave(KaigiProofsV1.prove(KaigiStatementV1.leave(state), blinding), state, participant)

    /** End the call as its host, with the opening that created it. */
    @JvmStatic
    @JvmOverloads
    fun end(state: KaigiCallStateV1, blinding: KaigiBlindingV1, endedAtMs: Long? = null): EndKaigiInstruction =
        end(KaigiProofsV1.prove(KaigiStatementV1.hostEnd(state), blinding), state, endedAtMs)

    /** Record the next usage segment as the host, with the opening that created the call. */
    @JvmStatic
    fun recordUsage(
        state: KaigiCallStateV1,
        blinding: KaigiBlindingV1,
        durationMs: Long,
        billedGas: Long,
    ): RecordKaigiUsageInstruction = recordUsage(
        KaigiProofsV1.prove(KaigiStatementV1.usage(state, durationMs, billedGas), blinding),
        state, durationMs, billedGas,
    )

    internal fun create(
        artifacts: KaigiProofArtifactsV1,
        callId: KaigiInstructionUtils.CallId,
        hostId: String,
        title: String? = null,
        description: String? = null,
        maxParticipants: Int? = null,
        gasRatePerMinute: Long = 0,
        metadata: Map<String, JsonValue> = emptyMap(),
        scheduledStartMs: Long? = null,
        roomPolicy: KaigiInstructionUtils.RoomPolicy = KaigiInstructionUtils.RoomPolicy("Authenticated", null),
        relayManifest: KaigiInstructionUtils.RelayManifest? = null,
    ): CreateKaigiInstruction = CreateKaigiInstruction.create(
        callId = callId,
        host = hostId,
        title = title,
        description = description,
        maxParticipants = maxParticipants,
        gasRatePerMinute = gasRatePerMinute,
        metadata = metadata,
        scheduledStartMs = scheduledStartMs,
        privacyMode = KaigiInstructionUtils.PrivacyMode("ZkRosterV1", null),
        roomPolicy = roomPolicy,
        relayManifest = relayManifest,
        commitment = artifacts.outputs.commitment,
        nullifierDigest = artifacts.outputs.nullifier,
        rosterRoot = root(artifacts),
        proofBase64 = proof(artifacts),
    )

    internal fun join(artifacts: KaigiProofArtifactsV1, state: KaigiCallStateV1, participant: String): JoinKaigiInstruction =
        JoinKaigiInstruction(
            state.callId, participant, artifacts.outputs.commitment, artifacts.outputs.nullifier,
            root(artifacts), proof(artifacts),
        )

    internal fun leave(artifacts: KaigiProofArtifactsV1, state: KaigiCallStateV1, participant: String): LeaveKaigiInstruction =
        LeaveKaigiInstruction(
            state.callId, participant, artifacts.outputs.commitment, artifacts.outputs.nullifier,
            root(artifacts), proof(artifacts),
        )

    internal fun end(artifacts: KaigiProofArtifactsV1, state: KaigiCallStateV1, endedAtMs: Long?): EndKaigiInstruction =
        EndKaigiInstruction(
            state.callId, endedAtMs, artifacts.outputs.commitment, artifacts.outputs.nullifier,
            root(artifacts), proof(artifacts),
        )

    internal fun recordUsage(
        artifacts: KaigiProofArtifactsV1, state: KaigiCallStateV1, durationMs: Long, billedGas: Long,
    ): RecordKaigiUsageInstruction = RecordKaigiUsageInstruction(
        state.callId, durationMs, billedGas, artifacts.outputs.nullifier, proof(artifacts),
    )

    private fun root(artifacts: KaigiProofArtifactsV1): String =
        HashLiteral.canonicalize(artifacts.outputs.preRosterRoot())

    private fun proof(artifacts: KaigiProofArtifactsV1): String =
        Base64.getEncoder().encodeToString(artifacts.proof())
}
