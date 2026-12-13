package org.hyperledger.iroha.sdk.tx

/**
 * One entry of a multisig signature bundle (`specs/account_id_commitment.md` section 5.4): the
 * index of the signing member in the canonical member list of the transaction's
 * [AuthorityWitness.Multisig] policy, and that member's signature over the transaction payload.
 * The member's key is carried once, by the witness.
 */
class MultisigSignature(
    /** Index of the signing member in the witness policy's canonical member list (`u16`). */
    @JvmField val member: Int,
    signature: ByteArray,
) {
    private val _signature: ByteArray = signature.copyOf()

    init {
        require(member in 0..0xFFFF) { "multisig member index must fit in u16" }
        require(_signature.isNotEmpty()) { "signature must not be empty" }
    }

    fun signature(): ByteArray = _signature.copyOf()

    override fun equals(other: Any?): Boolean =
        other is MultisigSignature && other.member == member && other._signature.contentEquals(_signature)

    override fun hashCode(): Int = member * 31 + _signature.contentHashCode()

    override fun toString(): String = "MultisigSignature(member=$member, ${_signature.size} signature bytes)"
}
