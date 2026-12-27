package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload
import org.hyperledger.iroha.sdk.address.decodePublicKeyLiteral
import org.hyperledger.iroha.sdk.address.encodePublicKeyMultihash
import org.hyperledger.iroha.sdk.address.requireCanonicalI105Address
import org.hyperledger.iroha.sdk.multisig.MultisigSpec

/** A local registration template. Only the policy's own domainless account can be registered. */
class MultisigRegisterInstruction(
    @JvmField val accountId: String,
    @JvmField val spec: MultisigSpec,
) : InstructionTemplate {
    init {
        requireCanonicalI105Address(accountId, "accountId")
        val discriminant = requireNotNull(AccountAddress.detectI105Discriminant(accountId))
        require(accountId == spec.accountAddress.toI105(discriminant)) {
            "accountId must match the multisig policy"
        }
    }

    override val kind: InstructionKind = InstructionKind.CUSTOM

    override val arguments: Map<String, String> = buildMap {
        put("action", ACTION)
        put("account", accountId)
        put("spec.policy.version", spec.policy.version.toString())
        put("spec.policy.threshold", spec.policy.threshold.toString())
        put("spec.transaction_ttl_ms", spec.transactionTtlMs.toString())
        spec.policy.members.forEachIndexed { index, member ->
            put("$MEMBERS.$index.public_key", encodePublicKeyMultihash(member.curveId, member.publicKey))
            put("$MEMBERS.$index.weight", member.weight.toString())
        }
    }

    override fun equals(other: Any?): Boolean =
        other is MultisigRegisterInstruction && accountId == other.accountId && spec == other.spec

    override fun hashCode(): Int = 31 * accountId.hashCode() + spec.hashCode()

    companion object {
        /** The action name in the local argument map. */
        const val ACTION = "MultisigRegister"
        private const val MEMBERS = "spec.policy.members"

        /** Read the complete, canonical argument map, with contiguous member indices. */
        @JvmStatic
        fun fromArguments(arguments: Map<String, String>): MultisigRegisterInstruction {
            fun field(key: String): String = requireNotNull(arguments[key]) { "Missing argument '$key'" }

            require(field("action") == ACTION) { "Incorrect registration action" }
            val count = arguments.keys.count { it.startsWith("$MEMBERS.") && it.endsWith(".public_key") }
            require(count in 1..0xFFFF) { "Expected one public key per policy member" }
            val members = List(count) { index ->
                val key = requireNotNull(decodePublicKeyLiteral(field("$MEMBERS.$index.public_key"))) {
                    "Expected a public-key multihash at index $index"
                }
                MultisigMemberPayload(key.curveId, field("$MEMBERS.$index.weight").toInt(), key.keyBytes)
            }
            val policy = MultisigPolicyPayload.of(
                field("spec.policy.version").toInt(), field("spec.policy.threshold").toInt(), members,
            )
            val spec = MultisigSpec(policy, field("spec.transaction_ttl_ms").toLong())
            val instruction = MultisigRegisterInstruction(field("account"), spec)
            require(instruction.arguments == arguments) { "Noncanonical multisig registration arguments" }
            return instruction
        }
    }
}
