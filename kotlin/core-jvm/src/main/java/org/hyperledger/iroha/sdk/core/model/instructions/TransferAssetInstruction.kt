package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.numeric.KotodamaQuantity

private const val ACTION = "TransferAsset"

/** Typed representation of the `TransferAsset` instruction. */
class TransferAssetInstruction private constructor(
    @JvmField val assetId: String,
    @JvmField val quantity: String,
    @JvmField val destinationAccountId: String,
    override val arguments: Map<String, String>,
) : InstructionTemplate {

    constructor(
        assetId: String,
        quantity: String,
        destinationAccountId: String,
    ) : this(
        assetId = requireNonBlankInstructionValue(assetId, "assetId"),
        quantity = requireCanonicalQuantity(quantity),
        destinationAccountId = requireNonBlankInstructionValue(destinationAccountId, "destinationAccountId"),
        arguments = linkedMapOf(
            "action" to ACTION,
            "asset" to assetId,
            "quantity" to quantity,
            "destination" to destinationAccountId,
        ),
    )

    constructor(
        assetId: String,
        quantity: KotodamaQuantity,
        destinationAccountId: String,
    ) : this(assetId, quantity.toString(), destinationAccountId)

    override val kind: InstructionKind get() = InstructionKind.TRANSFER

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is TransferAssetInstruction) return false
        return assetId == other.assetId
            && quantity == other.quantity
            && destinationAccountId == other.destinationAccountId
    }

    override fun hashCode(): Int {
        var result = assetId.hashCode()
        result = 31 * result + quantity.hashCode()
        result = 31 * result + destinationAccountId.hashCode()
        return result
    }

    companion object {
        @JvmStatic
        fun fromArguments(arguments: Map<String, String>): TransferAssetInstruction {
            val assetId = arguments.requiredArgument("asset")
            val quantity = arguments.requiredArgument("quantity")
            val destinationAccountId = arguments.requiredArgument("destination")
            return TransferAssetInstruction(
                assetId = assetId,
                quantity = requireCanonicalQuantity(quantity),
                destinationAccountId = destinationAccountId,
                arguments = LinkedHashMap(arguments),
            )
        }
    }
}
