package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.numeric.KotodamaQuantity

private const val ACTION = "ForceTransferRwa"

/** Typed representation of the `ForceTransferRwa` instruction. */
class ForceTransferRwaInstruction private constructor(
    @JvmField val rwaId: String,
    @JvmField val quantity: String,
    @JvmField val destinationAccountId: String,
    override val arguments: Map<String, String>,
) : InstructionTemplate {

    constructor(
        rwaId: String,
        quantity: String,
        destinationAccountId: String,
    ) : this(
        rwaId = requireNonBlankInstructionValue(rwaId, "rwaId"),
        quantity = requireCanonicalQuantity(quantity),
        destinationAccountId = requireNonBlankInstructionValue(destinationAccountId, "destinationAccountId"),
        arguments = linkedMapOf(
            "action" to ACTION,
            "rwa" to rwaId,
            "quantity" to quantity,
            "destination" to destinationAccountId,
        ),
    )

    constructor(
        rwaId: String,
        quantity: KotodamaQuantity,
        destinationAccountId: String,
    ) : this(rwaId, quantity.toString(), destinationAccountId)

    override val kind: InstructionKind = InstructionKind.CUSTOM

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ForceTransferRwaInstruction) return false
        return rwaId == other.rwaId
            && quantity == other.quantity
            && destinationAccountId == other.destinationAccountId
    }

    override fun hashCode(): Int = listOf(rwaId, quantity, destinationAccountId).hashCode()

    companion object {
        @JvmStatic
        fun fromArguments(arguments: Map<String, String>): ForceTransferRwaInstruction {
            val rwaId = arguments.requiredArgument("rwa")
            val quantity = arguments.requiredArgument("quantity")
            val destinationAccountId = arguments.requiredArgument("destination")
            return ForceTransferRwaInstruction(
                rwaId = rwaId,
                quantity = requireCanonicalQuantity(quantity),
                destinationAccountId = destinationAccountId,
                arguments = LinkedHashMap(arguments),
            )
        }
    }
}
