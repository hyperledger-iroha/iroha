package org.hyperledger.iroha.sdk.kaigi

import java.security.SecureRandom
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiWirePayloadEncoderV1

/**
 * The Ed25519 key that signs one deposit's vouchers. It is not an account key.
 *
 * Use a new key for each deposit, and keep its exported bytes under owner-only custody until the
 * deposit is closed.
 */
class KaigiVoucherKeyV1(seed: ByteArray) : KaigiSecretV1(seed, "voucher key") {
    private val verifyingKey: ByteArray = try {
        borrow { KaigiProofNativeV1.call { voucherPublicKey(it) } }
    } catch (refused: KaigiProofExceptionV1) {
        close()
        throw refused
    }

    /** The public key that the deposit names. */
    fun publicKey(): ByteArray = verifyingKey.copyOf()

    /** Acknowledge service. The host keeps only the newest voucher. */
    fun sign(body: KaigiUsageVoucherBodyV1): KaigiUsageVoucherV1 =
        KaigiUsageVoucherV1.fromFrame(borrow { KaigiProofNativeV1.call { signVoucher(body.frame(), it) } })

    override fun toString(): String = "KaigiVoucherKeyV1([REDACTED])"

    companion object {
        /** Create a new key from the operating system's random source. */
        @JvmStatic
        fun generate(): KaigiVoucherKeyV1 {
            val seed = ByteArray(KaigiSecretV1.BYTE_LENGTH).also { SecureRandom().nextBytes(it) }
            return try {
                KaigiVoucherKeyV1(seed)
            } finally {
                seed.fill(0)
            }
        }
    }
}

/**
 * What a member acknowledges to the host.
 *
 * [payer] is the member's original account, [serial] the deposit the voucher draws on, and
 * [cumulativeMs] all service received since that deposit. Unsigned values use the signed carrier
 * of the same width.
 */
class KaigiUsageVoucherBodyV1 internal constructor(
    @JvmField val networkId: NetworkId,
    instance: ByteArray,
    @JvmField val payer: String,
    @JvmField val serial: Long,
    @JvmField val cumulativeMs: Long,
) {
    /** Acknowledge service in one call. */
    constructor(call: KaigiCallInstanceV1, payer: String, serial: Long, cumulativeMs: Long) :
        this(call.networkId, call.instance(), payer, serial, cumulativeMs)

    private val hash = markedHash(instance, "instance")
    private val account = KaigiWirePayloadEncoderV1.account(payer)

    init {
        if (cumulativeMs == 0L) throw invalidStatement("a voucher must acknowledge some service")
    }

    /** Run of the call that was served. */
    fun instance(): ByteArray = hash.copyOf()

    /** Canonical Norito frame. */
    fun frame(): ByteArray = KaigiWirePayloadEncoderV1.encodeTyped(SCHEMA, *fields())

    /** Digest that the voucher key signs. */
    fun signingDigest(): ByteArray = KaigiProofNativeV1.call { voucherDigest(frame()) }

    internal fun fields(): Array<ByteArray> = arrayOf(
        networkId.bytes(), hash, account,
        KaigiWirePayloadEncoderV1.uint(serial, 64), KaigiWirePayloadEncoderV1.uint(cumulativeMs, 64),
    )

    override fun equals(other: Any?): Boolean =
        other is KaigiUsageVoucherBodyV1 && frame().contentEquals(other.frame())

    override fun hashCode(): Int = frame().contentHashCode()

    private companion object {
        const val SCHEMA = "iroha_data_model::kaigi::session::KaigiUsageVoucherBodyV1"
    }
}

/** A member's signed acknowledgement of service received. The member sends it to the host off the ledger. */
class KaigiUsageVoucherV1 internal constructor(@JvmField val body: KaigiUsageVoucherBodyV1, signature: ByteArray) {
    private val signed = signature.copyOf()

    /** Ed25519 signature over [KaigiUsageVoucherBodyV1.signingDigest]. */
    fun signature(): ByteArray = signed.copyOf()

    /** Canonical Norito frame. */
    fun frame(): ByteArray = KaigiWirePayloadEncoderV1.encodeTyped(SCHEMA, *fields())

    /**
     * Check the signature under the public voucher key that the deposit names.
     *
     * @throws KaigiProofExceptionV1 unless that key signed exactly this voucher.
     */
    fun verify(voucherPublicKey: ByteArray) {
        KaigiProofNativeV1.call { verifyVoucher(frame(), voucherPublicKey.copyOf()) }
    }

    internal fun fields(): Array<ByteArray> = arrayOf(
        KaigiWirePayloadEncoderV1.struct(*body.fields()), signed,
    )

    override fun equals(other: Any?): Boolean = other is KaigiUsageVoucherV1 && frame().contentEquals(other.frame())

    override fun hashCode(): Int = frame().contentHashCode()

    companion object {
        private const val SCHEMA = "iroha_data_model::kaigi::session::KaigiUsageVoucherV1"
        private const val MAX_BYTES = 1024
        private const val SIGNATURE_BYTES = 64

        /**
         * Read one canonical voucher frame. This does not check the signature.
         *
         * @throws KaigiProofExceptionV1 for any other bytes.
         */
        @JvmStatic
        fun fromFrame(frame: ByteArray): KaigiUsageVoucherV1 {
            val voucher = try {
                val fields = KaigiWirePayloadEncoderV1.decodeTyped(SCHEMA, frame, MAX_BYTES)
                val body = KaigiWirePayloadEncoderV1.Reader(fields.field())
                val signature = fields.field()
                require(signature.size == SIGNATURE_BYTES) { "a voucher signature must be $SIGNATURE_BYTES bytes" }
                KaigiUsageVoucherV1(
                    KaigiUsageVoucherBodyV1(
                        NetworkId.fromBytes(body.field()),
                        body.field(),
                        KaigiWirePayloadEncoderV1.readAccount(body.field()),
                        KaigiWirePayloadEncoderV1.readUInt(body.field(), 64),
                        KaigiWirePayloadEncoderV1.readUInt(body.field(), 64),
                    ),
                    signature,
                )
            } catch (error: IllegalArgumentException) {
                throw invalidStatement("invalid Kaigi usage voucher frame: ${error.message}")
            }
            // One encoding per voucher: trailing, padded and re-framed bytes differ here.
            if (!voucher.frame().contentEquals(frame)) {
                throw invalidStatement("Kaigi usage voucher frame is not canonical")
            }
            return voucher
        }
    }
}
