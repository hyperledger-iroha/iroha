package org.hyperledger.iroha.sdk.tx

import java.util.Optional
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission

/**
 * A signed transaction: the signature, the payload, an optional multisig bundle and the
 * authority witness, in the order of the Norito record (`specs/account_id_commitment.md`
 * sections 5.2 and 5.4). The witness carries the authority's controller outside the signed
 * payload and the transaction hash.
 *
 * Construction enforces the structural rules of section 5.3 that need no key: a single-key
 * witness comes without a bundle and a multisig witness with one (step W2b), the primary
 * signature is the first entry's, every entry names a member of the witness policy, and every
 * entry's signature has its member algorithm's canonical shape. Whether the witness binds the
 * authority is checked by [AuthorityWitness.binds].
 */
class SignedTransaction private constructor(
    encodedPayload: ByteArray,
    signature: ByteArray,
    private val authorityWitness: AuthorityWitness,
    private val schemaName: String,
    private val keyAlias: String?,
    exportedKeyBundle: ByteArray?,
    blsPublicKey: ByteArray?,
    private val multisigSignatures: MultisigSignatures?,
) {
    private val _encodedPayload: ByteArray = encodedPayload.copyOf()
    private val _signature: ByteArray = signature.copyOf()
    private val _exportedKeyBundle: ByteArray? = exportedKeyBundle?.copyOf()
    private val _blsPublicKey: ByteArray? = blsPublicKey?.copyOf()

    init {
        when (val witness = authorityWitness) {
            is AuthorityWitness.Single -> require(multisigSignatures == null) {
                "a single-key authority carries no multisig signature bundle"
            }
            is AuthorityWitness.Multisig -> {
                val entries = requireNotNull(multisigSignatures) {
                    "a multisig authority carries a multisig signature bundle"
                }.signatures
                require(entries[0].signature().contentEquals(_signature)) {
                    "the primary signature must be the first bundle entry's"
                }
                for (entry in entries) {
                    val member = requireNotNull(witness.members.getOrNull(entry.member)) {
                        "multisig signature names member ${entry.member} outside the witness policy"
                    }
                    require(SignatureAdmission.isValid(member.algorithm, entry.signature())) {
                        "malformed ${member.algorithm.wireName} signature for multisig member ${entry.member}"
                    }
                }
            }
        }
    }

    constructor(
        encodedPayload: ByteArray,
        signature: ByteArray,
        authorityWitness: AuthorityWitness,
        schemaName: String,
    ) : this(encodedPayload, signature, authorityWitness, schemaName, null, null, null, null)

    constructor(
        encodedPayload: ByteArray,
        signature: ByteArray,
        authorityWitness: AuthorityWitness,
        schemaName: String,
        keyAlias: String?,
    ) : this(encodedPayload, signature, authorityWitness, schemaName, keyAlias, null, null, null)

    constructor(
        encodedPayload: ByteArray,
        signature: ByteArray,
        authorityWitness: AuthorityWitness,
        schemaName: String,
        keyAlias: String?,
        exportedKeyBundle: ByteArray?,
    ) : this(encodedPayload, signature, authorityWitness, schemaName, keyAlias, exportedKeyBundle, null, null)

    fun encodedPayload(): ByteArray = _encodedPayload.copyOf()

    fun signature(): ByteArray = _signature.copyOf()

    /** The authority's controller (section 5.2). */
    fun authorityWitness(): AuthorityWitness = authorityWitness

    fun blsPublicKey(): Optional<ByteArray> =
        if (_blsPublicKey == null) Optional.empty() else Optional.of(_blsPublicKey.copyOf())

    fun schemaName(): String = schemaName

    fun keyAlias(): Optional<String> = Optional.ofNullable(keyAlias)

    fun exportedKeyBundle(): Optional<ByteArray> =
        if (_exportedKeyBundle == null) Optional.empty() else Optional.of(_exportedKeyBundle.copyOf())

    fun multisigSignatures(): Optional<MultisigSignatures> = Optional.ofNullable(multisigSignatures)

    fun toBuilder(): Builder = builder()
        .setEncodedPayload(encodedPayload())
        .setSignature(signature())
        .setAuthorityWitness(authorityWitness)
        .setSchemaName(schemaName)
        .setKeyAlias(keyAlias)
        .setExportedKeyBundle(exportedKeyBundle().orElse(null))
        .setBlsPublicKey(blsPublicKey().orElse(null))
        .setMultisigSignatures(multisigSignatures().orElse(null))

    class Builder {
        private var encodedPayload: ByteArray? = null
        private var signature: ByteArray? = null
        private var authorityWitness: AuthorityWitness? = null
        private var schemaName: String? = null
        private var keyAlias: String? = null
        private var exportedKeyBundle: ByteArray? = null
        private var blsPublicKey: ByteArray? = null
        private var multisigSignatures: MultisigSignatures? = null

        fun setEncodedPayload(encodedPayload: ByteArray?): Builder = apply {
            this.encodedPayload = encodedPayload?.copyOf()
        }

        fun setSignature(signature: ByteArray?): Builder = apply {
            this.signature = signature?.copyOf()
        }

        fun setAuthorityWitness(authorityWitness: AuthorityWitness?): Builder = apply {
            this.authorityWitness = authorityWitness
        }

        fun setSchemaName(schemaName: String?): Builder = apply {
            this.schemaName = schemaName
        }

        fun setKeyAlias(keyAlias: String?): Builder = apply {
            this.keyAlias = keyAlias
        }

        fun setExportedKeyBundle(exportedKeyBundle: ByteArray?): Builder = apply {
            this.exportedKeyBundle = exportedKeyBundle?.copyOf()
        }

        fun setBlsPublicKey(blsPublicKey: ByteArray?): Builder = apply {
            this.blsPublicKey = blsPublicKey?.copyOf()
        }

        fun setMultisigSignatures(multisigSignatures: MultisigSignatures?): Builder = apply {
            this.multisigSignatures = multisigSignatures
        }

        fun setMultisigSignatures(signatures: List<MultisigSignature>?): Builder = apply {
            this.multisigSignatures = signatures?.let { MultisigSignatures.of(it) }
        }

        fun build(): SignedTransaction {
            check(encodedPayload != null && signature != null && authorityWitness != null && schemaName != null) {
                "encodedPayload, signature, authorityWitness, and schemaName must be provided"
            }
            return SignedTransaction(
                encodedPayload!!,
                signature!!,
                authorityWitness!!,
                schemaName!!,
                keyAlias,
                exportedKeyBundle,
                blsPublicKey,
                multisigSignatures,
            )
        }
    }

    companion object {
        @JvmStatic
        fun builder(): Builder = Builder()
    }
}
