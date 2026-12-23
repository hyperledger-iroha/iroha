package org.hyperledger.iroha.sdk.kaigi

import org.hyperledger.iroha.sdk.core.model.instructions.KaigiAuthorizationScalarV1

/**
 * Public values derived from a statement and its private opening.
 *
 * [nullifier] is the usage commitment of a usage statement.
 */
class KaigiProofOutputsV1(
    @JvmField val commitment: KaigiAuthorizationScalarV1,
    @JvmField val nullifier: KaigiAuthorizationScalarV1,
    preRosterRoot: ByteArray,
) {
    private val root = preRosterRoot.copyOf()

    init {
        require(root.size == 32) { "preRosterRoot must contain exactly 32 bytes" }
    }

    /**
     * Pre-state digest: a participation digest for join and leave, the empty roster root for
     * create, else the authorization root.
     */
    fun preRosterRoot(): ByteArray = root.copyOf()

    internal fun toBytes(): ByteArray = commitment.toLeBytes() + nullifier.toLeBytes() + root

    override fun equals(other: Any?): Boolean =
        other is KaigiProofOutputsV1 && toBytes().contentEquals(other.toBytes())

    override fun hashCode(): Int = toBytes().contentHashCode()

    internal companion object {
        const val BYTE_LENGTH = 96

        fun of(bytes: ByteArray): KaigiProofOutputsV1 = KaigiProofOutputsV1(
            KaigiAuthorizationScalarV1.fromLeBytes(bytes.copyOfRange(0, 32)),
            KaigiAuthorizationScalarV1.fromLeBytes(bytes.copyOfRange(32, 64)),
            bytes.copyOfRange(64, BYTE_LENGTH),
        )
    }
}

/** The public outputs of a statement and its canonical proof envelope. */
class KaigiProofArtifactsV1(@JvmField val outputs: KaigiProofOutputsV1, proof: ByteArray) {
    private val envelope = proof.copyOf()

    /** Canonical Norito `OpenVerifyEnvelope`. */
    fun proof(): ByteArray = envelope.copyOf()

    internal fun toBytes(): ByteArray = outputs.toBytes() + envelope

    override fun equals(other: Any?): Boolean =
        other is KaigiProofArtifactsV1 && outputs == other.outputs && envelope.contentEquals(other.envelope)

    override fun hashCode(): Int = envelope.contentHashCode()
}

/** Derivation, proving and verification of private Kaigi statements in the native bridge. */
object KaigiProofsV1 {
    /** Authorization key hash of this build, then its usage key hash. */
    @JvmStatic
    fun verifyingKeyHashes(): List<ByteArray> {
        val hashes = KaigiProofNativeV1.call { verifyingKeyHashes() }
        return listOf(hashes.copyOfRange(0, 32), hashes.copyOfRange(32, 64))
    }

    /** Derive the commitment, nullifier and pre-state digest without proving. */
    @JvmStatic
    fun derive(statement: KaigiStatementV1, blinding: KaigiBlindingV1): KaigiProofOutputsV1 =
        KaigiProofOutputsV1.of(
            blinding.borrow { KaigiProofNativeV1.call { derive(statement.frame(), it) } },
        )

    /** Prove a statement. The proof has passed local verification when this returns. */
    @JvmStatic
    fun prove(statement: KaigiStatementV1, blinding: KaigiBlindingV1): KaigiProofArtifactsV1 {
        val artifacts = blinding.borrow { KaigiProofNativeV1.call { prove(statement.frame(), it) } }
        return KaigiProofArtifactsV1(
            KaigiProofOutputsV1.of(artifacts),
            artifacts.copyOfRange(KaigiProofOutputsV1.BYTE_LENGTH, artifacts.size),
        )
    }

    /**
     * Verify artifacts under the key hash that the network's certified ZK policy pins.
     *
     * @throws KaigiProofExceptionV1 unless the proof establishes exactly this statement.
     */
    @JvmStatic
    fun verify(statement: KaigiStatementV1, artifacts: KaigiProofArtifactsV1, verifyingKeyHash: ByteArray) {
        KaigiProofNativeV1.call { verify(statement.frame(), artifacts.toBytes(), verifyingKeyHash.copyOf()) }
    }
}
