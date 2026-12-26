package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.numeric.KotodamaQuantity

private const val ACTION = "RedeemRwa"

/** Typed representation of the `RedeemRwa` instruction. */
class RedeemRwaInstruction private constructor(
    @JvmField val rwaId: String,
    @JvmField val quantity: String,
    override val arguments: Map<String, String>,
) : InstructionTemplate {

    constructor(rwaId: String, quantity: String) : this(
        rwaId = requireNonBlankInstructionValue(rwaId, "rwaId"),
        quantity = requireCanonicalQuantity(quantity),
        arguments = linkedMapOf(
            "action" to ACTION,
            "rwa" to rwaId,
            "quantity" to quantity,
        ),
    )

    /** Construct from a lossless validated quantity value. */
    constructor(rwaId: String, quantity: KotodamaQuantity) : this(rwaId, quantity.toString())

    override val kind: InstructionKind = InstructionKind.CUSTOM

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is RedeemRwaInstruction) return false
        return rwaId == other.rwaId && quantity == other.quantity
    }

    override fun hashCode(): Int = listOf(rwaId, quantity).hashCode()

    companion object {
        @JvmStatic
        fun fromArguments(arguments: Map<String, String>): RedeemRwaInstruction {
            val rwaId = arguments.requiredArgument("rwa")
            val quantity = arguments.requiredArgument("quantity")
            return RedeemRwaInstruction(
                rwaId = rwaId,
                quantity = requireCanonicalQuantity(quantity),
                arguments = LinkedHashMap(arguments),
            )
        }
    }
}
