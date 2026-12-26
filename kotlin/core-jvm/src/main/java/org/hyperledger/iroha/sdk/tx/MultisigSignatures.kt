package org.hyperledger.iroha.sdk.tx

/**
 * A multisig signature bundle in canonical form (`specs/account_id_commitment.md` section 5.4):
 * at least one entry, member indices strictly increasing. Admission refuses any other bundle
 * (`NoSignatures`, `NonCanonicalMultisigSignatures`), so the SDK never builds one.
 */
class MultisigSignatures private constructor(signatures: List<MultisigSignature>) {

    private val _signatures: List<MultisigSignature> = java.util.Collections.unmodifiableList(signatures.toList())

    init {
        require(_signatures.isNotEmpty()) { "a multisig signature bundle must not be empty" }
        for (index in 1 until _signatures.size) {
            require(_signatures[index - 1].member < _signatures[index].member) {
                "multisig signature members must be strictly increasing"
            }
        }
    }

    val signatures: List<MultisigSignature> get() = _signatures

    companion object {
        @JvmStatic
        fun of(signatures: List<MultisigSignature>): MultisigSignatures =
            MultisigSignatures(signatures)

        @JvmStatic
        fun of(vararg signatures: MultisigSignature): MultisigSignatures =
            MultisigSignatures(signatures.toList())
    }
}
