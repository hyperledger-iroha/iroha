package org.hyperledger.iroha.sdk.connect

import org.hyperledger.iroha.sdk.norito.NoritoAdapters
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.TypeAdapter

private val UINT32 = NoritoAdapters.uint(32)

internal val ROLE_ADAPTER: TypeAdapter<ConnectRole> =
    object : TypeAdapter<ConnectRole> {
        override fun encode(encoder: NoritoEncoder, value: ConnectRole) {
            UINT32.encode(encoder, if (value == ConnectRole.WALLET) 1L else 0L)
        }

        override fun decode(decoder: NoritoDecoder): ConnectRole =
            when (val tag = UINT32.decode(decoder).toInt()) {
                0 -> ConnectRole.APP
                1 -> ConnectRole.WALLET
                else -> throw IllegalArgumentException("Unknown Connect role tag: $tag")
            }
    }

internal class WalletSignature(val algorithm: Int, signature: ByteArray) {
    private val bytes = signature.copyOf()

    fun signature(): ByteArray = bytes.copyOf()

    object Adapter : TypeAdapter<WalletSignature> {
        private val byteVector = NoritoAdapters.byteVecAdapter()

        override fun encode(encoder: NoritoEncoder, value: WalletSignature) {
            writeField(encoder, UINT32, value.algorithm.toLong())
            writeField(encoder, byteVector, value.bytes)
        }

        override fun decode(decoder: NoritoDecoder): WalletSignature {
            val algorithm = decodeField(decoder, UINT32, "wallet_signature.algorithm")
            val signature = decodeField(decoder, byteVector, "wallet_signature.signature")
            return WalletSignature(algorithm.toInt(), signature)
        }
    }
}

/** Nested fields in both Connect frames and envelopes inherit the parent layout. */
internal fun <T> writeField(encoder: NoritoEncoder, adapter: TypeAdapter<T>, value: T) {
    val child = encoder.childEncoder()
    adapter.encode(child, value)
    val bytes = child.toByteArray()
    encoder.writeLength(bytes.size.toLong(), (encoder.flags and NoritoHeader.COMPACT_LEN) != 0)
    encoder.writeBytes(bytes)
}

internal fun <T> decodeField(decoder: NoritoDecoder, adapter: TypeAdapter<T>, fieldName: String): T {
    val length = decoder.readLength(decoder.compactLenActive())
    val child = NoritoDecoder(decoder.readBytes(length.toInt()), decoder.flags)
    val value = adapter.decode(child)
    require(child.remaining() == 0) { "$fieldName trailing bytes: ${child.remaining()}" }
    return value
}
