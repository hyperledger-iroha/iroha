package org.hyperledger.iroha.sdk.tx.norito

import java.util.Optional
import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.norito.NoritoAdapters
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.TypeAdapter
import org.hyperledger.iroha.sdk.norito.WireLayout
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.MultisigSignature
import org.hyperledger.iroha.sdk.tx.MultisigSignatures
import org.hyperledger.iroha.sdk.tx.SignedTransaction

/**
 * The Norito form of [SignedTransaction]: the record `(signature, payload, multisig_signatures,
 * authority_witness)` of Rust `transaction::signed::SignedTransaction`
 * (`specs/account_id_commitment.md` sections 5.2 and 5.4). A multisig bundle entry is
 * `(member: u16, signature)`; the member's key is carried once, by the witness policy.
 */
object SignedTransactionEncoder {

    private const val VERSION_BYTE: Byte = 0x01
    private const val SIGNED_SCHEMA = "iroha.transaction.SignedTransaction.v1"
    private val BYTE_VECTOR_ADAPTER: TypeAdapter<ByteArray> = NoritoAdapters.byteVecAdapter()
    private val U16_ADAPTER: TypeAdapter<Long> = NoritoAdapters.uint(16)
    private val SIGNATURE_ADAPTER: TypeAdapter<ByteArray> = TransactionSignatureAdapter()
    private val MULTISIG_SIGNATURE_ADAPTER: TypeAdapter<MultisigSignature> =
        MultisigSignatureNoritoAdapter()
    private val MULTISIG_SIGNATURE_LIST_ADAPTER: TypeAdapter<List<MultisigSignature>> =
        NoritoAdapters.sequence(MULTISIG_SIGNATURE_ADAPTER)
    private val MULTISIG_SIGNATURES_ADAPTER: TypeAdapter<MultisigSignatures> =
        MultisigSignaturesNoritoAdapter()
    private val MULTISIG_SIGNATURES_OPTION_ADAPTER: TypeAdapter<Optional<MultisigSignatures>> =
        NoritoAdapters.option(MULTISIG_SIGNATURES_ADAPTER)

    @JvmStatic
    @Throws(NoritoException::class)
    fun encode(transaction: SignedTransaction): ByteArray = encode(transaction, WireLayout.COMPACT)

    /**
     * Encodes the bare signed transaction in an explicit layout.
     *
     * The witness must bind the payload's authority, including unsigned policy members.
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
     * Decodes a bare signed transaction for inspection in the layout its owner names.
     * The carried witness remains untrusted until [AuthorityWitness.binds] succeeds.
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

    private object SignedTransactionAdapter : TypeAdapter<SignedTransaction> {
        override fun encode(encoder: NoritoEncoder, value: SignedTransaction) {
            val payloadBytes = value.encodedPayload()
            val payload = TransactionPayloadAdapter.validateCanonicalPayloadBytes(payloadBytes, encoder.layout)
            val witness = value.authorityWitness()
            require(witness.binds(AccountIdCodec.parse(payload.authority, null))) {
                "Authority witness does not bind the transaction authority"
            }
            encodeSizedField(encoder, SIGNATURE_ADAPTER, value.signature())
            encodeSizedRawField(encoder, payloadBytes)
            encodeSizedField(encoder, MULTISIG_SIGNATURES_OPTION_ADAPTER, value.multisigSignatures())
            encodeSizedField(encoder, AuthorityWitnessCodec.ADAPTER, witness)
        }

        override fun decode(decoder: NoritoDecoder): SignedTransaction {
            val signature = decodeSizedField(decoder, SIGNATURE_ADAPTER, "signature")
            val payloadBytes = decodeSizedRawField(decoder, "payload")
            val multisigSignatures = decodeSizedField(
                decoder,
                MULTISIG_SIGNATURES_OPTION_ADAPTER,
                "multisig_signatures",
            )
            val authorityWitness = decodeSizedField(decoder, AuthorityWitnessCodec.ADAPTER, "authority_witness")
            TransactionPayloadAdapter.validateCanonicalPayloadBytes(payloadBytes, decoder.layout)
            return SignedTransaction.builder()
                .setEncodedPayload(payloadBytes)
                .setSignature(signature)
                .setAuthorityWitness(authorityWitness)
                .setSchemaName(SIGNED_SCHEMA)
                .setMultisigSignatures(multisigSignatures.orElse(null))
                .build()
        }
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

    private class MultisigSignatureNoritoAdapter : TypeAdapter<MultisigSignature> {
        override fun encode(encoder: NoritoEncoder, value: MultisigSignature) {
            encodeSizedField(encoder, U16_ADAPTER, value.member.toLong())
            encodeSizedField(encoder, BYTE_VECTOR_ADAPTER, value.signature())
        }

        override fun decode(decoder: NoritoDecoder): MultisigSignature {
            val member = decodeSizedField(decoder, U16_ADAPTER, "multisig.member")
            val signature = decodeSizedField(decoder, BYTE_VECTOR_ADAPTER, "multisig.signature")
            return MultisigSignature(member.toInt(), signature)
        }
    }

    private class MultisigSignaturesNoritoAdapter : TypeAdapter<MultisigSignatures> {
        override fun encode(encoder: NoritoEncoder, value: MultisigSignatures) {
            encodeSizedField(encoder, MULTISIG_SIGNATURE_LIST_ADAPTER, value.signatures)
        }

        override fun decode(decoder: NoritoDecoder): MultisigSignatures {
            return MultisigSignatures.of(decodeSizedField(decoder, MULTISIG_SIGNATURE_LIST_ADAPTER, "multisig.signatures"))
        }
    }

    private fun <T> decodeSizedField(decoder: NoritoDecoder, adapter: TypeAdapter<T>, fieldName: String): T {
        val child = NoritoDecoder(decodeSizedRawField(decoder, fieldName), decoder.flags)
        val value = adapter.decode(child)
        require(child.remaining() == 0) { "Trailing bytes after $fieldName payload" }
        return value
    }
}
