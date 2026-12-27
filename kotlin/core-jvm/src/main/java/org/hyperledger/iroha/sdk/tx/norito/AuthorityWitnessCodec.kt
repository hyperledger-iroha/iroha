package org.hyperledger.iroha.sdk.tx.norito

import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.norito.NoritoAdapters
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.TypeAdapter
import org.hyperledger.iroha.sdk.norito.WireLayout
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.AuthorityWitnessMember

/**
 * The Norito form of [AuthorityWitness] (`specs/account_id_commitment.md` section 5.2; Rust
 * `account/witness.rs`, pinned by `account/witness/codec_tests.rs`).
 *
 * The derived record layout of `norito.md`: an enum variant is its tag (`Single` 0, `Multisig`
 * 1) and its fields, every field is length-framed, a sequence count is a `u64` in the minor-0
 * layouts, an `Algorithm` is its wire tag as an enum discriminant, and a key is a `Vec<u8>` (count,
 * then the raw bytes). In the default compact layout an Ed25519 single-key witness is 50 bytes.
 * The decoder checks framing and the algorithm wire tag and validates no key.
 */
object AuthorityWitnessCodec {
    private const val SINGLE_TAG = 0L
    private const val MULTISIG_TAG = 1L
    private val RAW_BYTES: TypeAdapter<ByteArray> = NoritoAdapters.rawByteVecAdapter()

    /** The bare encoding of [witness] in [layout] (default compact), without a Norito header. */
    @JvmStatic
    @JvmOverloads
    fun encode(witness: AuthorityWitness, layout: WireLayout = WireLayout.COMPACT): ByteArray {
        val encoder = NoritoEncoder(layout)
        ADAPTER.encode(encoder, witness)
        return encoder.toByteArray()
    }

    /** Decodes exactly one bare witness in [layout] (default compact). */
    @JvmStatic
    @JvmOverloads
    fun decode(encoded: ByteArray, layout: WireLayout = WireLayout.COMPACT): AuthorityWitness {
        val decoder = NoritoDecoder(encoded, layout.code)
        val witness = ADAPTER.decode(decoder)
        require(decoder.remaining() == 0) { "Trailing bytes after authority witness" }
        return witness
    }

    internal val ADAPTER: TypeAdapter<AuthorityWitness> = object : TypeAdapter<AuthorityWitness> {
        override fun encode(encoder: NoritoEncoder, value: AuthorityWitness) {
            when (value) {
                is AuthorityWitness.Single -> {
                    encoder.writeEnumTag(SINGLE_TAG)
                    writeField(encoder) { encodeAlgorithm(it, value.algorithm) }
                    writeField(encoder) { RAW_BYTES.encode(it, value.key()) }
                }
                is AuthorityWitness.Multisig -> {
                    encoder.writeEnumTag(MULTISIG_TAG)
                    writeField(encoder) { policy ->
                        writeField(policy) { it.writeUInt(value.version.toLong(), 8) }
                        writeField(policy) { it.writeUInt(value.threshold.toLong(), 16) }
                        writeField(policy) { members ->
                            members.writeCount(value.members.size.toLong())
                            for (member in value.members) {
                                writeField(members) { encodeMember(it, member) }
                            }
                        }
                    }
                }
            }
        }

        override fun decode(decoder: NoritoDecoder): AuthorityWitness =
            when (val tag = decoder.readEnumTag()) {
                SINGLE_TAG -> {
                    val algorithm = readField(decoder, "witness algorithm", ::decodeAlgorithm)
                    val key = readField(decoder, "witness key") { RAW_BYTES.decode(it) }
                    AuthorityWitness.Single(algorithm, key)
                }
                MULTISIG_TAG -> readField(decoder, "witness policy") { policy ->
                    val version = readField(policy, "witness policy version") { it.readUInt(8).toInt() }
                    val threshold = readField(policy, "witness policy threshold") { it.readUInt(16).toInt() }
                    val members = readField(policy, "witness policy members", ::decodeMembers)
                    AuthorityWitness.Multisig(version, threshold, members)
                }
                else -> throw IllegalArgumentException("Unknown authority witness variant: $tag")
            }
    }

    private fun encodeMember(encoder: NoritoEncoder, member: AuthorityWitnessMember) {
        writeField(encoder) { encodeAlgorithm(it, member.algorithm) }
        writeField(encoder) { RAW_BYTES.encode(it, member.key()) }
        writeField(encoder) { it.writeUInt(member.weight.toLong(), 16) }
    }

    private fun decodeMembers(decoder: NoritoDecoder): List<AuthorityWitnessMember> {
        val count = decoder.readCount()
        // Every member takes at least its length prefix: bound the count before allocating.
        require(count in 0L..decoder.remaining().toLong()) { "Witness member count exceeds encoded bounds" }
        val members = ArrayList<AuthorityWitnessMember>(count.toInt())
        for (index in 0 until count.toInt()) {
            members.add(readField(decoder, "witness member $index") { member ->
                val algorithm = readField(member, "witness member $index algorithm", ::decodeAlgorithm)
                val key = readField(member, "witness member $index key") { RAW_BYTES.decode(it) }
                val weight = readField(member, "witness member $index weight") { it.readUInt(16).toInt() }
                AuthorityWitnessMember(algorithm, key, weight)
            })
        }
        return members
    }

    private fun encodeAlgorithm(encoder: NoritoEncoder, algorithm: SigningAlgorithm) {
        encoder.writeEnumTag(algorithm.bridgeCode.toLong())
    }

    private fun decodeAlgorithm(decoder: NoritoDecoder): SigningAlgorithm {
        val tag = decoder.readEnumTag()
        return SigningAlgorithm.values().firstOrNull { it.bridgeCode.toLong() == tag }
            ?: throw IllegalArgumentException("Unknown algorithm wire tag in authority witness: $tag")
    }

    private inline fun writeField(encoder: NoritoEncoder, body: (NoritoEncoder) -> Unit) {
        val child = encoder.childEncoder()
        body(child)
        val payload = child.toByteArray()
        encoder.writeLength(payload.size.toLong(), (encoder.flags and NoritoHeader.COMPACT_LEN) != 0)
        encoder.writeBytes(payload)
    }

    private inline fun <T> readField(decoder: NoritoDecoder, field: String, read: (NoritoDecoder) -> T): T {
        val length = decoder.readLength(decoder.compactLenActive())
        require(length in 0L..decoder.remaining().toLong()) { "$field length exceeds the payload" }
        val child = NoritoDecoder(decoder.readBytes(length.toInt()), decoder.flags)
        val value = read(child)
        require(child.remaining() == 0) { "Trailing bytes after $field" }
        return value
    }
}
