package org.hyperledger.iroha.sdk.tx.norito

import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.address.AccountIdController
import org.hyperledger.iroha.sdk.address.compactPublicKeyPayload
import org.hyperledger.iroha.sdk.norito.NoritoAdapters
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.TypeAdapter
import org.hyperledger.iroha.sdk.norito.WireLayout
import org.hyperledger.iroha.sdk.tx.MultisigSignature
import org.hyperledger.iroha.sdk.tx.MultisigSignatures
import org.hyperledger.iroha.sdk.tx.SignedTransaction

object SignedTransactionEncoder {

    private const val VERSION_BYTE: Byte = 0x01
    private const val SIGNED_SCHEMA = "iroha.transaction.SignedTransaction.v1"
    private val BYTE_VECTOR_ADAPTER: TypeAdapter<ByteArray> = NoritoAdapters.byteVecAdapter()
    private val SIGNATURE_ADAPTER: TypeAdapter<ByteArray> = TransactionSignatureAdapter()
    private val KEY_BYTES = NoritoAdapters.rawByteVecAdapter()
    private val ALGORITHM = NoritoAdapters.enumTag()
    private val UINT8 = NoritoAdapters.uint(8)
    private val UINT16 = NoritoAdapters.uint(16)

    @JvmStatic
    @Throws(NoritoException::class)
    fun encode(transaction: SignedTransaction): ByteArray = encode(transaction, WireLayout.COMPACT)

    /**
     * Encodes the bare signed transaction in an explicit layout.
     *
     * The transaction's payload bytes must already be the exact canonical payload in that
     * layout ([NoritoJavaCodecAdapter] with the same `layout`): the signature covers their hash,
     * and payload bytes of the other layout are refused. [WireLayout.COMPACT] is the current
     * transaction layout; [WireLayout.DENSE] is `norito.md`, "Dense layout (header minor 1)".
     */
    @JvmStatic
    @Throws(NoritoException::class)
    fun encode(transaction: SignedTransaction, layout: WireLayout): ByteArray {
        try {
            return TransactionPayloadAdapter.encodeBare(transaction, SignedTransactionAdapter, layout)
        } catch (ex: Exception) {
            throw NoritoException("Failed to encode signed transaction", ex)
        }
    }

    /**
     * Encodes the versioned wire form. Its version byte names the current compact layout.
     *
     * TODO(dense-activation): no version byte selects the dense layout yet, so there is no
     * versioned dense form.
     */
    @JvmStatic
    @Throws(NoritoException::class)
    fun encodeVersioned(transaction: SignedTransaction): ByteArray {
        val bare = encode(transaction)
        val out = ByteArray(1 + bare.size)
        out[0] = VERSION_BYTE
        System.arraycopy(bare, 0, out, 1, bare.size)
        return out
    }

    @JvmStatic
    @Throws(NoritoException::class)
    fun decode(encoded: ByteArray): SignedTransaction = decode(encoded, WireLayout.COMPACT)

    /**
     * Decodes a bare signed transaction in the layout its owner names. Bytes of the other
     * layout are refused rather than reinterpreted.
     */
    @JvmStatic
    @Throws(NoritoException::class)
    fun decode(encoded: ByteArray, layout: WireLayout): SignedTransaction {
        try {
            return TransactionPayloadAdapter.decodeBare(encoded, SignedTransactionAdapter, layout)
        } catch (ex: Exception) {
            throw NoritoException("Failed to decode signed transaction", ex)
        }
    }

    @JvmStatic
    @Throws(NoritoException::class)
    fun decodeVersioned(encoded: ByteArray): SignedTransaction {
        try {
            require(encoded.isNotEmpty()) { "Versioned signed transaction must not be empty" }
            require(encoded[0] == VERSION_BYTE) {
                "Unsupported signed transaction version byte: ${encoded[0].toInt() and 0xFF}"
            }
            return decode(encoded.copyOfRange(1, encoded.size))
        } catch (ex: NoritoException) {
            throw ex
        } catch (ex: Exception) {
            throw NoritoException("Failed to decode versioned signed transaction", ex)
        }
    }

    // The current AccountId embeds the controller. Resolve it from the exact canonical
    // payload, never from unsigned signer metadata or an independently supplied witness.
    private fun controller(payload: ByteArray, layout: WireLayout): AccountIdController {
        val authority = TransactionPayloadAdapter.validateCanonicalPayloadBytes(payload, layout).authority
        return AccountIdCodec.controllerOf(AccountIdCodec.parse(authority, null))
    }

    private object SignedTransactionAdapter : TypeAdapter<SignedTransaction> {
        override fun encode(encoder: NoritoEncoder, value: SignedTransaction) {
            val payload = value.encodedPayload()
            val controller = controller(payload, encoder.layout)
            val primary = value.signature()
            val bundle = value.multisigSignatures()
            require(bundle.isPresent == !controller.isSingle) { "Signature bundle differs from authority class" }
            encodeSizedField(encoder, SIGNATURE_ADAPTER, primary)
            encodeSizedRawField(encoder, payload)
            encodeSizedField(encoder, NoritoAdapters.option(BundleAdapter(controller, primary)), bundle)
            encodeSizedRawField(encoder, witness(controller, encoder.layout))
        }

        override fun decode(decoder: NoritoDecoder): SignedTransaction {
            val signature = decodeSizedField(decoder, SIGNATURE_ADAPTER, "signature")
            val payload = decodeSizedRawField(decoder, "payload")
            val bundle = decodeSizedRawField(decoder, "multisig_signatures")
            val carried = decodeSizedRawField(decoder, "authority_witness")
            val controller = controller(payload, decoder.layout)
            // Equality checks the whole framed policy, including unused members, without
            // interpreting a key or allocating a member list from untrusted witness bytes.
            require(carried.contentEquals(witness(controller, decoder.layout))) {
                "Authority witness differs from the signed payload"
            }
            val child = NoritoDecoder(bundle, decoder.flags)
            val signatures = NoritoAdapters.option(BundleAdapter(controller, signature)).decode(child)
            require(child.remaining() == 0 && signatures.isPresent == !controller.isSingle) {
                "Signature bundle differs from authority class"
            }
            val key = if (controller.isSingle) controller.publicKeyPayload().dropTag() else ByteArray(0)
            return SignedTransaction.builder()
                .setEncodedPayload(payload)
                .setSignature(signature)
                .setPublicKey(key)
                .setSchemaName(SIGNED_SCHEMA)
                .setMultisigSignatures(signatures.orElse(null))
                .build()
        }
    }

    private fun ByteArray.dropTag(): ByteArray = copyOfRange(1, size)

    // AuthorityWitness uses a fieldless Algorithm enum and raw Vec<u8>. Neither the
    // account's compact one-byte tag nor the signature's ConstVec layout belongs here.
    private fun encodeWitnessKey(encoder: NoritoEncoder, compact: ByteArray) {
        encodeSizedField(encoder, ALGORITHM, compact[0].toLong() and 0xFF)
        encodeSizedField(encoder, KEY_BYTES, compact.dropTag())
    }

    private fun witness(controller: AccountIdController, layout: WireLayout): ByteArray {
        val encoder = NoritoEncoder(layout)
        if (controller.isSingle) {
            encoder.writeEnumTag(0)
            encodeWitnessKey(encoder, controller.publicKeyPayload())
        } else {
            encoder.writeEnumTag(1)
            val policy = requireNotNull(controller.multisigPolicy)
            require(policy.members.size in 1..65535) { "Invalid authority policy size" }
            val body = encoder.childEncoder()
            encodeSizedField(body, UINT8, policy.version.toLong())
            encodeSizedField(body, UINT16, policy.threshold.toLong())
            val sequence = body.childEncoder()
            sequence.writeCount(policy.members.size.toLong())
            for (member in policy.members) {
                val entry = sequence.childEncoder()
                encodeWitnessKey(entry, compactPublicKeyPayload(member.curveId, member.publicKey))
                encodeSizedField(entry, UINT16, member.weight.toLong())
                encodeSizedRawField(sequence, entry.toByteArray())
            }
            encodeSizedRawField(body, sequence.toByteArray())
            encodeSizedRawField(encoder, body.toByteArray())
        }
        return encoder.toByteArray()
    }

    private fun <T> encodeSizedField(encoder: NoritoEncoder, adapter: TypeAdapter<T>, value: T) {
        val child = encoder.childEncoder()
        adapter.encode(child, value)
        encodeSizedRawField(encoder, child.toByteArray())
    }

    private fun encodeSizedRawField(encoder: NoritoEncoder, payload: ByteArray) {
        val compact = (encoder.flags and NoritoHeader.COMPACT_LEN) != 0
        encoder.writeLength(payload.size.toLong(), compact)
        encoder.writeBytes(payload)
    }

    private fun decodeSizedRawField(decoder: NoritoDecoder, fieldName: String): ByteArray {
        val length = decoder.readLength(decoder.compactLenActive())
        require(length <= Int.MAX_VALUE) { "$fieldName payload too large" }
        return decoder.readBytes(length.toInt())
    }

    private class TransactionSignatureAdapter : TypeAdapter<ByteArray> {
        override fun encode(encoder: NoritoEncoder, value: ByteArray) {
            encodeSizedField(encoder, BYTE_VECTOR_ADAPTER, value)
        }

        override fun decode(decoder: NoritoDecoder): ByteArray {
            return decodeSizedField(decoder, BYTE_VECTOR_ADAPTER, "signature.bytes")
        }
    }

    // Signing inputs identify keys. Only their strictly increasing u16 positions in
    // the complete, canonical witness policy are carried in the signature bundle.
    private class BundleAdapter(
        controller: AccountIdController,
        private val primary: ByteArray,
    ) : TypeAdapter<MultisigSignatures> {
        private val members = controller.multisigPolicy?.members.orEmpty()

        private fun requireCanonical(entries: List<MultisigSignature>) {
            require(entries.isNotEmpty() && entries.size <= members.size) { "Invalid multisig signature count" }
            require(entries.first().signature().contentEquals(primary)) {
                "Primary signature must equal the first policy member signature in the bundle"
            }
        }

        override fun encode(encoder: NoritoEncoder, value: MultisigSignatures) {
            val entries = value.signatures
            requireCanonical(entries)
            val sequence = encoder.childEncoder()
            sequence.writeCount(entries.size.toLong())
            var next = 0
            for (signature in entries) {
                val publicKey = signature.publicKey()
                while (next < members.size &&
                    (members[next].curveId != signature.curveId || !members[next].publicKey.contentEquals(publicKey))
                ) next++
                require(next < members.size) { "Multisig signer missing, repeated or out of policy order" }
                val entry = sequence.childEncoder()
                encodeSizedField(entry, UINT16, next.toLong())
                encodeSizedField(entry, BYTE_VECTOR_ADAPTER, signature.signature())
                encodeSizedRawField(sequence, entry.toByteArray())
                next++
            }
            encodeSizedRawField(encoder, sequence.toByteArray())
        }

        override fun decode(decoder: NoritoDecoder): MultisigSignatures {
            val sequence = NoritoDecoder(decodeSizedRawField(decoder, "multisig.signatures"), decoder.flags)
            val count = sequence.readCount()
            require(count in 1L..members.size.toLong() && count <= sequence.remaining().toLong()) {
                "Invalid multisig signature count"
            }
            var previous = -1
            val entries = List(count.toInt()) {
                val entry = NoritoDecoder(decodeSizedRawField(sequence, "multisig.entry"), sequence.flags)
                val index = decodeSizedField(entry, UINT16, "multisig.member").toInt()
                require(index in (previous + 1) until members.size) { "Invalid multisig member index" }
                previous = index
                val signature = decodeSizedField(entry, BYTE_VECTOR_ADAPTER, "multisig.signature")
                require(entry.remaining() == 0) { "Trailing bytes after multisig entry" }
                val member = members[index]
                MultisigSignature.fromCurveId(member.curveId, member.publicKey, signature)
            }
            require(sequence.remaining() == 0) { "Trailing bytes after multisig signatures" }
            requireCanonical(entries)
            return MultisigSignatures.of(entries)
        }
    }

    private fun <T> decodeSizedField(decoder: NoritoDecoder, adapter: TypeAdapter<T>, fieldName: String): T {
        val payload = decodeSizedRawField(decoder, fieldName)
        val child = NoritoDecoder(payload, decoder.flags)
        if (adapter === BYTE_VECTOR_ADAPTER) {
            val count = NoritoDecoder(payload, decoder.flags).readCount()
            require(count <= payload.size.toLong()) { "Signature count exceeds encoded bounds" }
        }
        val value = adapter.decode(child)
        require(child.remaining() == 0) { "Trailing bytes after $fieldName payload" }
        return value
    }
}
