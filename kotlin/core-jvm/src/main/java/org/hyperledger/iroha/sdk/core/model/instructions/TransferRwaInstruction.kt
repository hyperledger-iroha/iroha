package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.numeric.KotodamaQuantity

private const val ACTION = "TransferRwa"

/** Typed representation of the `TransferRwa` instruction. */
class TransferRwaInstruction private constructor(
    @JvmField val sourceAccountId: String,
    @JvmField val rwaId: String,
    @JvmField val quantity: String,
    @JvmField val destinationAccountId: String,
    override val arguments: Map<String, String>,
) : InstructionTemplate {

    constructor(
        sourceAccountId: String,
        rwaId: String,
        quantity: String,
        destinationAccountId: String,
    ) : this(
        sourceAccountId = requireNonBlankInstructionValue(sourceAccountId, "sourceAccountId"),
        rwaId = requireNonBlankInstructionValue(rwaId, "rwaId"),
        quantity = requireCanonicalQuantity(quantity),
        destinationAccountId = requireNonBlankInstructionValue(destinationAccountId, "destinationAccountId"),
        arguments = linkedMapOf(
            "action" to ACTION,
            "source" to sourceAccountId,
            "rwa" to rwaId,
            "quantity" to quantity,
            "destination" to destinationAccountId,
        ),
    )

    constructor(
        sourceAccountId: String,
        rwaId: String,
        quantity: KotodamaQuantity,
        destinationAccountId: String,
    ) : this(sourceAccountId, rwaId, quantity.toString(), destinationAccountId)

    override val kind: InstructionKind = InstructionKind.CUSTOM

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is TransferRwaInstruction) return false
        return sourceAccountId == other.sourceAccountId
            && rwaId == other.rwaId
            && quantity == other.quantity
            && destinationAccountId == other.destinationAccountId
    }

    override fun hashCode(): Int {
        var result = sourceAccountId.hashCode()
        result = 31 * result + rwaId.hashCode()
        result = 31 * result + quantity.hashCode()
        result = 31 * result + destinationAccountId.hashCode()
        return result
    }

    companion object {
        @JvmStatic
        fun fromArguments(arguments: Map<String, String>): TransferRwaInstruction {
            val sourceAccountId = arguments.requiredArgument("source")
            val rwaId = arguments.requiredArgument("rwa")
            val quantity = arguments.requiredArgument("quantity")
            val destinationAccountId = arguments.requiredArgument("destination")
            return TransferRwaInstruction(
                sourceAccountId = sourceAccountId,
                rwaId = rwaId,
                quantity = requireCanonicalQuantity(quantity),
                destinationAccountId = destinationAccountId,
                arguments = LinkedHashMap(arguments),
            )
        }
    }
}
