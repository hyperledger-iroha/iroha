package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.core.model.InstructionBox
import org.hyperledger.iroha.sdk.core.model.InstructionPayload

/**
 * Produces an `InstructionBox`. Implementations capture the typed fields for each instruction
 * variant before converting to the argument-map representation used by local helpers. Transaction
 * encoding still requires wire-framed instruction payloads.
 */
interface InstructionTemplate : InstructionPayload {

    fun toInstructionBox(): InstructionBox = InstructionBox.of(this)
}

/** Read a mandatory argument without trimming the caller's value. */
@JvmSynthetic
internal fun Map<String, String>.requiredArgument(key: String): String {
    val value = this[key]
    require(!value.isNullOrBlank()) { "Instruction argument '$key' is required" }
    return value
}

/** Check a constructor field using its public parameter name. */
@JvmSynthetic
internal fun requireNonBlankInstructionValue(value: String, name: String): String {
    require(value.isNotBlank()) { "$name must not be blank" }
    return value
}
