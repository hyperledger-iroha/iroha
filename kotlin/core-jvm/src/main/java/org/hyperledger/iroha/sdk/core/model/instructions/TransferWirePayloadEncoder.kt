// Copyright 2024 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.address.AccountAddressException
import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.address.AccountIdController
import org.hyperledger.iroha.sdk.address.AssetDefinitionIdEncoder
import org.hyperledger.iroha.sdk.core.model.InstructionBox
import org.hyperledger.iroha.sdk.norito.NoritoAdapters
import org.hyperledger.iroha.sdk.norito.NoritoCodec
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.SchemaHash
import org.hyperledger.iroha.sdk.norito.TypeAdapter
import org.hyperledger.iroha.sdk.numeric.KotodamaQuantity
import java.math.BigInteger
import java.nio.charset.StandardCharsets

/**
 * Encodes single transfers and ordered transfer batches in framed Norito.
 * A batch leg signs two accounts and one definition. Only single transfers
 * carry an explicit source balance scope.
 *
 * This encoder creates wire payloads for transfer instructions that can be properly decoded by
 * the Rust Iroha server. The single transfer wire format uses:
 *
 * - Wire name: "iroha.transfer"
 * - Payload: Norito-framed TransferBox enum with Asset variant
 *
 * The TransferBox::Asset variant contains:
 *
 * - source: AssetId (the asset to transfer from)
 * - object: Quantity (amount to transfer)
 * - destination: AccountId (recipient account)
 */
object TransferWirePayloadEncoder {

    /** Wire name for transfer instructions in Iroha. */
    const val WIRE_NAME: String = "iroha.transfer"

    /** Wire identifier of the native five-field transfer batch instruction. */
    const val BATCH_WIRE_NAME: String = "iroha.transfer_batch"
    private const val BATCH_SCHEMA_PATH = "iroha_data_model::isi::transfer::TransferAssetBatch"

    /** Schema path for TransferBox payloads. Must match Rust type name exactly. */
    private const val SCHEMA_PATH = "iroha_data_model::isi::transfer::TransferBox"

    /** TransferBox enum discriminant for Asset variant. */
    private const val TRANSFER_BOX_ASSET_DISCRIMINANT = 2

    private val UINT8_ADAPTER: TypeAdapter<Long> = NoritoAdapters.uint(8)
    private val UINT16_ADAPTER: TypeAdapter<Long> = NoritoAdapters.uint(16)
    private val UINT32_ADAPTER: TypeAdapter<Long> = NoritoAdapters.uint(32)
    private val BYTE_VECTOR_ADAPTER: TypeAdapter<ByteArray> = NoritoAdapters.byteVecAdapter()

    /**
     * Encodes an asset transfer instruction as a wire-framed InstructionBox.
     *
     * @param assetId The internal asset balance-bucket literal
     * (`<base58-asset-definition-id>#<i105-account-id>` with an optional
     * `#dataspace:<id>` suffix; canonical asset-definition ids are Base58)
     * @param amount The canonical quantity to transfer as a string (e.g., "10" or "10.5")
     * @param destinationAccountId The recipient's account ID
     * @return InstructionBox with wire payload ready for Norito encoding
     */
    @JvmStatic
    fun encodeAssetTransfer(assetId: String, amount: String, destinationAccountId: String): InstructionBox {
        val wirePayload = encodeTransferBox(assetId, amount, destinationAccountId)
        return InstructionBox.fromWirePayload(WIRE_NAME, wirePayload)
    }

    /** Encodes an asset transfer from a lossless validated quantity value. */
    @JvmStatic
    fun encodeAssetTransfer(
        assetId: String,
        quantity: KotodamaQuantity,
        destinationAccountId: String,
    ): InstructionBox = encodeAssetTransfer(assetId, quantity.toString(), destinationAccountId)

    /** A rejected leg rolls back an atomic batch. Independent legs may settle separately. */
    enum class BatchMode(internal val tag: Long) {
        ATOMIC(0),
        INDEPENDENT(1),
    }

    /** Exact signed fields in receipt order. Account IDs use I105 and the definition uses Base58. */
    class BatchLeg(
        val legId: String,
        val sourceAccountId: String,
        val destinationAccountId: String,
        val assetDefinitionId: String,
        val amount: String,
    ) {
        init {
            // Match Rust str::trim (Unicode White_Space), including NEXT LINE.
            val unpadded = legId.trim { Character.isSpaceChar(it) || it in '\t'..'\r' || it == '\u0085' }
            require(legId.isNotEmpty() && legId == unpadded &&
                StandardCharsets.UTF_8.newEncoder().canEncode(legId)) {
                "Transfer batch leg ID must be nonempty, unpadded and valid Unicode"
            }
            require(KotodamaQuantity.parseCanonical(amount).mantissa.signum() > 0) {
                "Transfer batch amount must be positive"
            }
        }
    }

    /** An ordered transfer batch. Decoding establishes the signed fields only. */
    class Batch(val mode: BatchMode, entries: List<BatchLeg>) {
        private val owned = entries.toList()
        val entries: List<BatchLeg> get() = owned.toList()

        init {
            require(owned.isNotEmpty()) { "A transfer batch requires at least one leg" }
            val ids = HashSet<String>()
            require(owned.all { ids.add(it.legId) }) { "Duplicate transfer batch leg ID" }
        }
    }

    /** Encode the chosen settlement mode and exact leg order without inferring an asset scope. */
    @JvmStatic
    fun encodeAssetTransferBatch(mode: BatchMode, entries: List<BatchLeg>): InstructionBox {
        val bytes = NoritoCodec.encode(Batch(mode, entries), BATCH_SCHEMA_PATH, BatchAdapter())
        return InstructionBox.fromWirePayload(BATCH_WIRE_NAME, bytes)
    }

    /** Read a canonical compact batch frame and render its domainless accounts for the given chain. */
    @JvmStatic
    fun decodeAssetTransferBatchPayload(wirePayload: ByteArray, chainDiscriminant: Int): Batch {
        val adapter = BatchAdapter(requireChainDiscriminant(chainDiscriminant))
        val batch = NoritoCodec.decode(wirePayload, adapter, BATCH_SCHEMA_PATH)
        require(wirePayload.contentEquals(NoritoCodec.encode(batch, BATCH_SCHEMA_PATH, adapter))) {
            "Transfer batch payload is not canonical"
        }
        return batch
    }

    /**
     * Encodes an `AccountId` bare payload using the same layout expected by transaction
     * instruction fields and larger authenticated compact-Norito structures.
     */
    @JvmStatic
    fun encodeAccountIdPayload(accountId: String): ByteArray {
        val parsed = AccountId.parse(accountId)
        val encoder = NoritoEncoder(NoritoCodec.DEFAULT_FLAGS)
        AccountIdAdapter().encode(encoder, parsed)
        return encoder.toByteArray()
    }

    /** Encodes a canonical `AssetDefinitionId` as a bare Norito payload. */
    @JvmStatic
    fun encodeAssetDefinitionIdPayload(assetDefinitionId: String): ByteArray {
        val parsed = AssetDefinitionId.fromAddress(assetDefinitionId)
        val encoder = NoritoEncoder(NoritoCodec.DEFAULT_FLAGS)
        AssetDefinitionIdAdapter().encode(encoder, parsed)
        return encoder.toByteArray()
    }

    /** Encodes a canonical non-negative `Quantity` as a bare Norito payload. */
    @JvmStatic
    fun encodeQuantityPayload(quantity: String): ByteArray {
        val parsed = parseQuantityAmount(quantity)
        val encoder = NoritoEncoder(NoritoCodec.DEFAULT_FLAGS)
        QuantityAdapter().encode(encoder, parsed)
        return encoder.toByteArray()
    }

    /** Encodes a lossless validated `Quantity` as a bare Norito payload. */
    @JvmStatic
    fun encodeQuantityPayload(quantity: KotodamaQuantity): ByteArray =
        encodeQuantityPayload(quantity.toString())

    /** Decode one bare canonical `Quantity` field without accepting alternate spellings. */
    internal fun decodeQuantityPayload(
        payload: ByteArray,
        flags: Int = NoritoCodec.DEFAULT_FLAGS,
    ): String {
        val decoder = NoritoDecoder(payload, flags)
        val quantity = QuantityAdapter().decode(decoder)
        require(decoder.remaining() == 0) { "Trailing bytes after Quantity payload" }
        val canonical = quantity.render()
        val encoder = NoritoEncoder(flags)
        QuantityAdapter().encode(encoder, quantity)
        require(payload.contentEquals(encoder.toByteArray())) {
            "Quantity payload is not canonical"
        }
        return canonical
    }

    /** Decodes a bare `AccountId` payload produced by [encodeAccountIdPayload]. */
    @JvmStatic
    internal fun decodeAccountIdPayload(
        payload: ByteArray,
        chainDiscriminant: Int,
        flags: Int = NoritoCodec.DEFAULT_FLAGS,
    ): String {
        requireChainDiscriminant(chainDiscriminant)
        val decoder = NoritoDecoder(payload, flags)
        val accountId = AccountIdAdapter().decode(decoder)
        require(decoder.remaining() == 0) { "Trailing bytes after AccountId payload" }
        return accountId.renderI105(chainDiscriminant)
    }

    /** Decodes a Norito-framed `TransferBox::Asset` payload. */
    @JvmStatic
    internal fun decodeAssetTransferPayload(
        wirePayload: ByteArray,
        chainDiscriminant: Int,
    ): DecodedAssetTransfer {
        requireChainDiscriminant(chainDiscriminant)
        val payload = NoritoCodec.decode(wirePayload, TransferAssetPayloadAdapter(), SCHEMA_PATH)
        return DecodedAssetTransfer(
            assetId = payload.source.render(chainDiscriminant),
            amount = payload.amount.render(),
            destinationAccountId = payload.destination.renderI105(chainDiscriminant),
        )
    }

    internal data class DecodedAssetTransfer(
        val assetId: String,
        val amount: String,
        val destinationAccountId: String,
    )

    /**
     * Encodes a fixed-size byte array as per-element length-prefixed bytes for `[u8; N]`.
     * Canonical SDK encoders use `COMPACT_LEN`, so each element length is a compact varint.
     */
    @JvmStatic
    fun encodeFixedByteArray(encoder: NoritoEncoder, bytes: ByteArray) {
        val compact = (encoder.flags and NoritoHeader.COMPACT_LEN) != 0
        for (b in bytes) {
            encoder.writeLength(1, compact)
            encoder.writeByte(b.toInt())
        }
    }

    private fun encodeTransferBox(assetIdStr: String, amount: String, destinationAccountIdStr: String): ByteArray {
        val quantity = parseQuantityAmount(amount)
        val assetId = AssetId.parse(assetIdStr)
        val destinationAccountId = AccountId.parse(destinationAccountIdStr)
        val payloadAdapter = TransferAssetPayloadAdapter()
        val payload = TransferAssetPayload(assetId, quantity, destinationAccountId)
        return NoritoCodec.encode(payload, SCHEMA_PATH, payloadAdapter)
    }

    private fun parseQuantityAmount(amount: String): QuantityValue {
        val quantity = KotodamaQuantity.parseCanonical(amount)
        return QuantityValue(quantity.mantissa, quantity.scale)
    }

    private class QuantityValue(val mantissa: BigInteger, val scale: Int) {
        init {
            val canonical = KotodamaQuantity.of(mantissa, scale)
            require(canonical.mantissa == mantissa && canonical.scale == scale) {
                "Asset transfer quantity is not canonically encoded"
            }
        }

        fun render(): String = KotodamaQuantity.of(mantissa, scale).toString()
    }

    private class TransferAssetPayload(val source: AssetId, val amount: QuantityValue, val destination: AccountId)

    private class AssetDefinitionId(definitionBytes: ByteArray) {
        private val _definitionBytes: ByteArray = definitionBytes.clone()
        init {
            require(_definitionBytes.size == 16) {
                "definitionBytes must be 16 bytes, got ${_definitionBytes.size}"
            }
        }
        fun definitionBytes(): ByteArray = _definitionBytes.clone()

        companion object {
            fun fromAddress(address: String): AssetDefinitionId =
                AssetDefinitionId(AssetDefinitionIdEncoder.parseAddressBytes(address))
        }
    }

    /** An instruction `AccountId`; [AccountIdCodec] owns its wire form and every read out of it. */
    private class AccountId(val controller: AccountIdController) {
        fun renderI105(chainDiscriminant: Int): String {
            val account = AccountIdCodec.accountOf(controller)
            return try {
                account.toI105(chainDiscriminant)
            } catch (e: AccountAddressException) {
                throw IllegalArgumentException("Invalid AccountController payload", e)
            }
        }

        companion object {
            fun parse(accountIdStr: String): AccountId {
                val address = try {
                    AccountIdCodec.parse(accountIdStr, null)
                } catch (e: AccountAddressException) {
                    throw IllegalArgumentException("AssetId.account must use canonical I105 form", e)
                }
                return AccountId(AccountIdCodec.controllerOf(address))
            }
        }
    }

    private class AssetId(
        val account: AccountId?,
        val definition: AssetDefinitionId,
        encodedAccountPayload: ByteArray?,
        scopePayload: ByteArray,
    ) {
        private val _encodedAccountPayload: ByteArray? = encodedAccountPayload?.clone()
        private val _scopePayload: ByteArray = scopePayload.clone()

        init {
            require(account != null || _encodedAccountPayload != null) {
                "AssetId requires either account or encodedAccountPayload"
            }
        }

        fun encodedAccountPayload(): ByteArray? = _encodedAccountPayload?.clone()
        fun scopePayload(): ByteArray = _scopePayload.clone()
        fun render(chainDiscriminant: Int): String {
            val accountId = account?.renderI105(chainDiscriminant)
                ?: decodeAccountIdPayload(
                    _encodedAccountPayload!!,
                    chainDiscriminant,
                    NoritoCodec.DEFAULT_FLAGS,
                )
            val definitionAddress = AssetDefinitionIdEncoder.encodeFromBytes(definition.definitionBytes())
            val scope = decodeAssetBalanceScopePayload(_scopePayload)
            return if (scope.isGlobal) {
                "$definitionAddress#$accountId"
            } else {
                "$definitionAddress#$accountId#dataspace:${java.lang.Long.toUnsignedString(scope.dataspaceId)}"
            }
        }

        companion object {
            fun parse(assetIdStr: String): AssetId {
                val parts = assetIdStr.split('#')
                require(parts.size == 2 || parts.size == 3) {
                    "AssetId must use internal '<base58-asset-definition-id>#<i105-account-id>' with optional '#dataspace:<id>' suffix; canonical asset-definition ids are Base58"
                }

                val assetDef = AssetDefinitionId.fromAddress(parts[0])
                val accountId = AccountId.parse(parts[1])
                val scopePayload = if (parts.size == 2) {
                    globalScopePayload()
                } else {
                    val match = Regex("^dataspace:(0|[1-9][0-9]*)$").matchEntire(parts[2])
                        ?: throw IllegalArgumentException(
                            "AssetId.scope must use a canonical 'dataspace:<u64>' suffix"
                        )
                    val dataspaceId = try {
                        java.lang.Long.parseUnsignedLong(match.groupValues[1])
                    } catch (error: NumberFormatException) {
                        throw IllegalArgumentException("AssetId.scope exceeds the u64 range", error)
                    }
                    encodeAssetBalanceScopePayload(
                        AssetBalanceScopePayload.dataspace(dataspaceId)
                    )
                }
                return AssetId(accountId, assetDef, null, scopePayload)
            }
        }
    }

    private class BatchAdapter(chainDiscriminant: Int? = null) : TypeAdapter<Batch> {
        private val leg = BatchLegAdapter(chainDiscriminant)
        private val sequence = NoritoAdapters.sequence(leg)

        override fun encode(encoder: NoritoEncoder, value: Batch) {
            encodeSizedField(encoder, UINT32_ADAPTER, value.mode.tag)
            encodeSizedField(encoder, sequence, value.entries)
        }

        override fun decode(decoder: NoritoDecoder): Batch {
            require(decoder.flags == NoritoCodec.DEFAULT_FLAGS) { "Expected a compact transfer batch" }
            val tag = decodeSizedTypedField(decoder, UINT32_ADAPTER, "TransferAssetBatch.mode")
            val mode = BatchMode.entries.singleOrNull { it.tag == tag }
                ?: throw IllegalArgumentException("Unknown transfer batch mode")
            val bytes = decodeSizedRawField(decoder, "TransferAssetBatch.entries")
            // Never preallocate a collection from a count supplied by the wire.
            val elements = NoritoDecoder(bytes, decoder.flags)
            val count = elements.readCount()
            require(count in 1..elements.remaining().toLong()) { "Invalid transfer batch length" }
            val legs = ArrayList<BatchLeg>()
            repeat(count.toInt()) {
                legs.add(decodeSizedTypedField(elements, leg, "TransferAssetBatchEntry"))
            }
            require(elements.remaining() == 0) { "Trailing transfer batch entries" }
            return Batch(mode, legs)
        }
    }

    private class BatchLegAdapter(private val chainDiscriminant: Int?) : TypeAdapter<BatchLeg> {
        private val text = NoritoAdapters.stringAdapter()
        private val account = AccountIdAdapter()
        private val definition = AssetDefinitionIdAdapter()
        private val quantity = QuantityAdapter()

        override fun encode(encoder: NoritoEncoder, value: BatchLeg) {
            encodeSizedField(encoder, text, value.legId)
            encodeSizedField(encoder, account, AccountId.parse(value.sourceAccountId))
            encodeSizedField(encoder, account, AccountId.parse(value.destinationAccountId))
            encodeSizedField(encoder, definition, AssetDefinitionId.fromAddress(value.assetDefinitionId))
            encodeSizedField(encoder, quantity, parseQuantityAmount(value.amount))
        }

        override fun decode(decoder: NoritoDecoder): BatchLeg {
            val chain = requireNotNull(chainDiscriminant)
            val id = decodeSizedTypedField(decoder, text, "leg_id")
            val from = decodeSizedTypedField(decoder, account, "from")
            val to = decodeSizedTypedField(decoder, account, "to")
            val asset = decodeSizedTypedField(decoder, definition, "asset_definition")
            val amount = decodeSizedTypedField(decoder, quantity, "amount")
            return BatchLeg(
                id, from.renderI105(chain), to.renderI105(chain),
                AssetDefinitionIdEncoder.encodeFromBytes(asset.definitionBytes()), amount.render(),
            )
        }
    }

    private class TransferAssetPayloadAdapter : TypeAdapter<TransferAssetPayload> {
        private val assetIdAdapter: TypeAdapter<AssetId> = AssetIdAdapter()
        private val accountIdAdapter: TypeAdapter<AccountId> = AccountIdAdapter()

        override fun encode(encoder: NoritoEncoder, value: TransferAssetPayload) {
            UINT32_ADAPTER.encode(encoder, TRANSFER_BOX_ASSET_DISCRIMINANT.toLong())
            val child = encoder.childEncoder()
            encodeTransferStruct(child, value)
            val variantPayload = child.toByteArray()
            writePayloadLength(encoder, variantPayload.size)
            encoder.writeBytes(variantPayload)
        }

        private fun encodeTransferStruct(encoder: NoritoEncoder, value: TransferAssetPayload) {
            encodeFieldWithLength(encoder, assetIdAdapter, value.source)
            encodeFieldWithLength(encoder, QuantityAdapter(), value.amount)
            encodeFieldWithLength(encoder, accountIdAdapter, value.destination)
        }

        private fun <T> encodeFieldWithLength(encoder: NoritoEncoder, adapter: TypeAdapter<T>, value: T) {
            val child = encoder.childEncoder()
            adapter.encode(child, value)
            val payload = child.toByteArray()
            writePayloadLength(encoder, payload.size)
            encoder.writeBytes(payload)
        }

        override fun decode(decoder: NoritoDecoder): TransferAssetPayload =
            decodeTransferBox(decoder)

        private fun decodeTransferBox(decoder: NoritoDecoder): TransferAssetPayload {
            val discriminant = UINT32_ADAPTER.decode(decoder)
            require(discriminant == TRANSFER_BOX_ASSET_DISCRIMINANT.toLong()) {
                "Unsupported TransferBox discriminant: $discriminant"
            }
            val payloadLength = checkedLength(
                decoder.readLength((decoder.flags and NoritoHeader.COMPACT_LEN) != 0),
                "TransferBox::Asset payload",
            )
            val payload = decoder.readBytes(payloadLength)
            val child = NoritoDecoder(payload, decoder.flags)
            val transfer = decodeTransferStruct(child)
            require(child.remaining() == 0) { "Trailing bytes after TransferBox::Asset payload" }
            return transfer
        }

        private fun decodeTransferStruct(decoder: NoritoDecoder): TransferAssetPayload {
            val source = decodeSizedTypedField(decoder, assetIdAdapter, "source")
            val amount = decodeSizedTypedField(decoder, QuantityAdapter(), "amount")
            val destination = decodeSizedTypedField(decoder, accountIdAdapter, "destination")
            return TransferAssetPayload(source, amount, destination)
        }
    }

    private class AssetDefinitionIdAdapter : TypeAdapter<AssetDefinitionId> {
        override fun encode(encoder: NoritoEncoder, value: AssetDefinitionId) {
            encodeFixedByteArray(encoder, value.definitionBytes())
        }

        override fun decode(decoder: NoritoDecoder): AssetDefinitionId =
            AssetDefinitionId(decodeFixedByteArray(decoder, 16, "AssetDefinitionId"))
    }

    private class AccountIdAdapter : TypeAdapter<AccountId> {
        override fun encode(encoder: NoritoEncoder, value: AccountId) {
            AccountIdCodec.encode(encoder, value.controller)
        }

        override fun decode(decoder: NoritoDecoder): AccountId = AccountId(AccountIdCodec.decode(decoder))
    }

    private class AssetIdAdapter : TypeAdapter<AssetId> {
        private val accountIdAdapter: TypeAdapter<AccountId> = AccountIdAdapter()
        private val assetDefIdAdapter: TypeAdapter<AssetDefinitionId> = AssetDefinitionIdAdapter()

        override fun encode(encoder: NoritoEncoder, value: AssetId) {
            val encodedAccountPayload = value.encodedAccountPayload()
            if (encodedAccountPayload != null) {
                writePayloadLength(encoder, encodedAccountPayload.size)
                encoder.writeBytes(encodedAccountPayload)
            } else {
                encodeFieldWithLength(encoder, accountIdAdapter, value.account!!)
            }
            encodeFieldWithLength(encoder, assetDefIdAdapter, value.definition)
            val scopePayload = value.scopePayload()
            writePayloadLength(encoder, scopePayload.size)
            encoder.writeBytes(scopePayload)
        }

        override fun decode(decoder: NoritoDecoder): AssetId =
            AssetId(
                account = decodeSizedTypedField(decoder, accountIdAdapter, "AssetId.account"),
                definition = decodeSizedTypedField(decoder, assetDefIdAdapter, "AssetId.definition"),
                encodedAccountPayload = null,
                scopePayload = decodeSizedRawField(decoder, "AssetId.scope"),
            )

        private fun <T> encodeFieldWithLength(encoder: NoritoEncoder, adapter: TypeAdapter<T>, value: T) {
            val child = encoder.childEncoder()
            adapter.encode(child, value)
            val payload = child.toByteArray()
            writePayloadLength(encoder, payload.size)
            encoder.writeBytes(payload)
        }
    }

    private class QuantityAdapter : TypeAdapter<QuantityValue> {
        override fun encode(encoder: NoritoEncoder, value: QuantityValue) {
            encodeFieldBigInt(encoder, value.mantissa)
            encodeFieldU32(encoder, value.scale)
        }

        override fun decode(decoder: NoritoDecoder): QuantityValue =
            decodeQuantity(decoder)

        private fun decodeQuantity(decoder: NoritoDecoder): QuantityValue {
            val mantissa = decodeFieldBigInt(decoder)
            val scale = Math.toIntExact(decodeFieldU32(decoder))
            require(scale in 0..28) { "Quantity scale exceeds Iroha limit of 28: $scale" }
            return QuantityValue(mantissa, scale)
        }

        private fun encodeFieldBigInt(encoder: NoritoEncoder, value: BigInteger) {
            val child = encoder.childEncoder()
            encodeBigInt(child, value)
            val payload = child.toByteArray()
            writePayloadLength(encoder, payload.size)
            encoder.writeBytes(payload)
        }

        private fun encodeFieldU32(encoder: NoritoEncoder, value: Int) {
            writePayloadLength(encoder, 4)
            UINT32_ADAPTER.encode(encoder, value.toLong())
        }

        private fun encodeBigInt(encoder: NoritoEncoder, value: BigInteger) {
            val twosCompBytes = toTwosComplementLittleEndian(value)
            encoder.writeUInt(twosCompBytes.size.toLong(), 32)
            encoder.writeBytes(twosCompBytes)
        }

        private fun decodeFieldBigInt(decoder: NoritoDecoder): BigInteger {
            val payload = decodeSizedRawField(decoder, "quantity mantissa")
            val child = NoritoDecoder(payload, decoder.flags)
            val byteLength = checkedLength(child.readUInt(32), "quantity mantissa byte length")
            val twosComplement = child.readBytes(byteLength)
            require(child.remaining() == 0) { "Trailing bytes after quantity mantissa payload" }
            val value = decodeBigInt(twosComplement)
            require(toTwosComplementLittleEndian(value).contentEquals(twosComplement)) {
                "Quantity mantissa is not canonical"
            }
            require(value.bitLength() < 512) {
                "Quantity mantissa exceeds Iroha limit of 512 bits: ${value.bitLength()}"
            }
            return value
        }

        private fun decodeFieldU32(decoder: NoritoDecoder): Long {
            val payload = decodeSizedRawField(decoder, "quantity scale")
            require(payload.size == 4) { "quantity scale payload must be 4 bytes" }
            val child = NoritoDecoder(payload, decoder.flags)
            val value = UINT32_ADAPTER.decode(child)
            require(child.remaining() == 0) { "Trailing bytes after quantity scale payload" }
            return value
        }

        private fun decodeBigInt(payload: ByteArray): BigInteger {
            if (payload.isEmpty()) return BigInteger.ZERO
            val bigEndian = ByteArray(payload.size)
            for (index in payload.indices) {
                bigEndian[index] = payload[payload.size - 1 - index]
            }
            return BigInteger(bigEndian)
        }

        private fun toTwosComplementLittleEndian(value: BigInteger): ByteArray {
            if (value.signum() == 0) return ByteArray(0)
            val twosCompBE = value.toByteArray()
            val result = ByteArray(twosCompBE.size)
            for (i in twosCompBE.indices) {
                result[i] = twosCompBE[twosCompBE.size - 1 - i]
            }
            var trimLen = result.size
            if (value.signum() > 0) {
                while (trimLen > 1 && result[trimLen - 1] == 0.toByte() && (result[trimLen - 2].toInt() and 0x80) == 0) {
                    trimLen--
                }
            } else {
                while (trimLen > 1 && result[trimLen - 1] == 0xFF.toByte() && (result[trimLen - 2].toInt() and 0x80) != 0) {
                    trimLen--
                }
            }
            return if (trimLen == result.size) result else result.copyOf(trimLen)
        }
    }

    private fun <T> encodeSizedField(encoder: NoritoEncoder, adapter: TypeAdapter<T>, value: T) {
        val child = encoder.childEncoder()
        adapter.encode(child, value)
        val payload = child.toByteArray()
        writePayloadLength(encoder, payload.size)
        encoder.writeBytes(payload)
    }

    private fun writePayloadLength(encoder: NoritoEncoder, size: Int) {
        encoder.writeLength(size.toLong(), (encoder.flags and NoritoHeader.COMPACT_LEN) != 0)
    }

    private fun decodeSizedRawField(decoder: NoritoDecoder, fieldName: String): ByteArray {
        val payloadLength = checkedLength(
            decoder.readLength((decoder.flags and NoritoHeader.COMPACT_LEN) != 0),
            "$fieldName payload",
        )
        return decoder.readBytes(payloadLength)
    }

    private fun globalScopePayload(): ByteArray {
        val encoder = NoritoEncoder(0)
        UINT32_ADAPTER.encode(encoder, 0L)
        return encoder.toByteArray()
    }

    private fun encodeAssetBalanceScopePayload(scope: AssetBalanceScopePayload): ByteArray {
        if (scope.isGlobal) return globalScopePayload()
        val encoder = NoritoEncoder(NoritoCodec.DEFAULT_FLAGS)
        UINT32_ADAPTER.encode(encoder, 1L)
        val child = encoder.childEncoder()
        writePayloadLength(child, 8)
        child.writeUInt(scope.dataspaceId, 64)
        val payload = child.toByteArray()
        writePayloadLength(encoder, payload.size)
        encoder.writeBytes(payload)
        return encoder.toByteArray()
    }

    private fun decodeAssetBalanceScopePayload(payload: ByteArray): AssetBalanceScopePayload {
        val decoder = NoritoDecoder(payload, NoritoCodec.DEFAULT_FLAGS)
        val tag = UINT32_ADAPTER.decode(decoder)
        return when (tag) {
            0L -> {
                require(decoder.remaining() == 0) { "Trailing bytes after global asset scope" }
                AssetBalanceScopePayload.global()
            }
            1L -> {
                val field = decodeSizedRawField(decoder, "dataspace asset scope")
                val child = NoritoDecoder(field, decoder.flags)
                val idPayload = decodeSizedRawField(child, "dataspace asset scope id")
                require(idPayload.size == 8) { "dataspace asset scope must contain a u64" }
                val idDecoder = NoritoDecoder(idPayload, child.flags)
                val dataspaceId = idDecoder.readUInt(64)
                require(idDecoder.remaining() == 0) { "Trailing bytes after dataspace asset scope id payload" }
                require(child.remaining() == 0) { "Trailing bytes after dataspace asset scope id" }
                require(decoder.remaining() == 0) { "Trailing bytes after dataspace asset scope" }
                AssetBalanceScopePayload.dataspace(dataspaceId)
            }
            else -> throw IllegalArgumentException("Unsupported AssetBalanceScope discriminant: $tag")
        }
    }

    private fun <T> decodeSizedTypedField(decoder: NoritoDecoder, adapter: TypeAdapter<T>, fieldName: String): T {
        val payloadLength = checkedLength(
            decoder.readLength((decoder.flags and NoritoHeader.COMPACT_LEN) != 0), "$fieldName payload")
        val payload = decoder.readBytes(payloadLength)
        val child = NoritoDecoder(payload, decoder.flags)
        val value = adapter.decode(child)
        require(child.remaining() == 0) { "Trailing bytes after $fieldName payload" }
        return value
    }

    private fun checkedLength(length: Long, fieldName: String): Int {
        require(length >= 0L) { "$fieldName must be non-negative" }
        require(length <= Int.MAX_VALUE) { "$fieldName too large" }
        return length.toInt()
    }

    private fun requireChainDiscriminant(value: Int): Int {
        require(value in 0..0xffff) { "chainDiscriminant must fit in u16" }
        return value
    }

    private fun decodeFixedByteArray(decoder: NoritoDecoder, length: Int, fieldName: String): ByteArray {
        val out = ByteArray(length)
        val compact = (decoder.flags and NoritoHeader.COMPACT_LEN) != 0
        for (index in 0 until length) {
            val elementLength = decoder.readLength(compact)
            require(elementLength == 1L) { "$fieldName element $index must contain exactly one byte" }
            out[index] = decoder.readByte().toByte()
        }
        return out
    }

    private class AssetBalanceScopePayload private constructor(val isGlobal: Boolean, val dataspaceId: Long) {
        companion object {
            fun global(): AssetBalanceScopePayload = AssetBalanceScopePayload(true, 0L)
            fun dataspace(dataspaceId: Long): AssetBalanceScopePayload = AssetBalanceScopePayload(false, dataspaceId)
        }
    }
}
