package org.hyperledger.iroha.sdk.address

import org.hyperledger.iroha.sdk.norito.NoritoAdapters
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.norito.TypeAdapter

/**
 * An account id as the wire carries it today: the controller embedded in the address, either
 * one compact public key (the Rust `Algorithm` wire tag, then the key bytes) or a multisig
 * policy. Built only by [AccountIdCodec].
 */
internal class AccountIdController private constructor(
    publicKeyPayload: ByteArray?,
    val multisigPolicy: MultisigPolicyPayload?,
) {
    private val publicKeyPayload: ByteArray? = publicKeyPayload?.copyOf()

    val isSingle: Boolean get() = multisigPolicy == null

    /** The compact public key of a single-key controller. */
    fun publicKeyPayload(): ByteArray =
        checkNotNull(publicKeyPayload) { "A multisig controller has no single public key" }.copyOf()

    internal companion object {
        fun single(publicKeyPayload: ByteArray): AccountIdController {
            require(publicKeyPayload.isNotEmpty()) { "public key payload must not be empty" }
            return AccountIdController(publicKeyPayload, null)
        }

        fun multisig(policy: MultisigPolicyPayload): AccountIdController = AccountIdController(null, policy)
    }
}

/**
 * The one owner of the account-id wire form and of every read out of an account id: its
 * canonical I105 text, controller class, curve, public key and multisig policy. The transaction
 * payload codec and the instruction wire encoders call this object; none of them writes or
 * reads an account id itself.
 *
 * Today an `AccountId` is written as its embedded `AccountController`: enum tag 0 and the sized
 * compact public key, or enum tag 1 and the sized multisig policy (sized version, sized
 * threshold, then the sized member sequence, each member a sized compact public key and a sized
 * weight, in canonical key order). `specs/account_id_commitment.md` replaces this form with the
 * 50-byte commitment; that change lands here alone.
 */
internal object AccountIdCodec {
    private const val SINGLE_CONTROLLER_TAG = 0L
    private const val MULTISIG_CONTROLLER_TAG = 1L
    private const val MULTISIG_POLICY_VERSION = 1

    private val ENUM_TAG: TypeAdapter<Long> = NoritoAdapters.enumTag()
    private val BYTE_VECTOR: TypeAdapter<ByteArray> = NoritoAdapters.byteVecAdapter()
    private val UINT8: TypeAdapter<Long> = NoritoAdapters.uint(8)
    private val UINT16: TypeAdapter<Long> = NoritoAdapters.uint(16)

    /**
     * The account a canonical I105 literal names, checked by the native validator; with a
     * [chainDiscriminant] the literal must name that chain.
     */
    fun parse(literal: String, chainDiscriminant: Int?): AccountAddress =
        AccountAddress.parseEncoded(literal, chainDiscriminant)

    /** The wire controller of [account]. */
    fun controllerOf(account: AccountAddress): AccountIdController {
        try {
            val single = account.singleKeyPayload()
            if (single != null) {
                return AccountIdController.single(compactPublicKeyPayload(single.curveId, single.publicKey))
            }
            val multisig = account.multisigPolicyPayload()
            if (multisig != null) {
                return AccountIdController.multisig(multisig)
            }
        } catch (e: AccountAddressException) {
            throw IllegalArgumentException("Failed to extract controller from canonical I105 account id", e)
        }
        throw IllegalArgumentException("Address contains neither single-key nor multisig controller")
    }

    /** The account [controller] embeds, checked by the native validator. */
    fun accountOf(controller: AccountIdController): AccountAddress {
        if (!controller.isSingle) {
            return try {
                AccountAddress.fromMultisigPolicy(controller.multisigPolicy!!)
            } catch (e: AccountAddressException) {
                throw IllegalArgumentException("Invalid multisig AccountController payload", e)
            }
        }
        val payload = decodeCompactPublicKeyPayload(controller.publicKeyPayload())
            ?: throw IllegalArgumentException("Invalid single-key AccountController payload")
        val algorithm = algorithmForCurveId(payload.curveId)
            ?: throw IllegalArgumentException("Unsupported curve id in AccountController payload: ${payload.curveId}")
        return try {
            AccountAddress.fromAccount(payload.keyBytes, algorithm)
        } catch (e: AccountAddressException) {
            throw IllegalArgumentException("Invalid single-key AccountController payload", e)
        }
    }

    /**
     * The canonical algorithm name of a single-key [account]'s curve, or null for a multisig
     * account or an unassigned curve. The ID names the algorithm in the clear; its key is never
     * read here (`specs/account_id_commitment.md` sections 2.2 and 6.3).
     *
     * Until the flip the curve is the embedded controller's.
     */
    fun singleKeyAlgorithm(account: AccountAddress): String? {
        val single = try {
            account.singleKeyPayload()
        } catch (e: AccountAddressException) {
            throw IllegalArgumentException("Failed to read the curve of a canonical account id", e)
        } ?: return null
        return algorithmForCurveId(single.curveId)
    }

    /**
     * The account one key controls: the account a single-key witness builds
     * (`specs/account_id_commitment.md` section 5.1). [algorithm] is the canonical algorithm
     * name and [publicKey] the canonical key payload.
     *
     * Until the flip the account embeds the key, so the native validator admits the key here.
     */
    @Throws(AccountAddressException::class)
    fun singleKeyAccount(algorithm: String, publicKey: ByteArray): AccountAddress =
        AccountAddress.fromAccount(publicKey, algorithm)

    /**
     * The account a multisig witness policy builds. Its members must already be in
     * `MultisigPolicy`'s canonical order (spec section 3.2): a witness is hashed as encoded and
     * never re-sorted, and its bundle entries name members by their index in that order.
     */
    @Throws(AccountAddressException::class)
    fun multisigAccount(version: Int, threshold: Int, members: List<MultisigMemberPayload>): AccountAddress {
        for (index in 1 until members.size) {
            val ordered = try {
                compareMultisigMemberKeys(members[index - 1], members[index]) < 0
            } catch (error: IllegalArgumentException) {
                throw AccountAddressException(AccountAddressErrorCode.UNKNOWN_CURVE, error.message ?: "unknown member curve")
            }
            if (!ordered) {
                throw AccountAddressException(
                    AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                    "InvalidMultisigPolicy: members are not in canonical order",
                )
            }
        }
        return AccountAddress.fromMultisigPolicy(MultisigPolicyPayload.of(version, threshold, members))
    }

    /** Writes [controller] as an `AccountId` in [encoder]'s layout. */
    fun encode(encoder: NoritoEncoder, controller: AccountIdController) {
        if (controller.isSingle) {
            ENUM_TAG.encode(encoder, SINGLE_CONTROLLER_TAG)
            encodeSized(encoder, BYTE_VECTOR, controller.publicKeyPayload())
            return
        }
        val policy = controller.multisigPolicy!!
        validateMultisigPolicy(policy.version, policy.threshold, policy.members)
        ENUM_TAG.encode(encoder, MULTISIG_CONTROLLER_TAG)
        val body = encoder.childEncoder()
        encodeSized(body, UINT8, policy.version.toLong())
        encodeSized(body, UINT16, policy.threshold.toLong())
        val members = body.childEncoder()
        members.writeCount(policy.members.size.toLong())
        for (member in policy.members) {
            val memberEncoder = members.childEncoder()
            encodeSized(memberEncoder, BYTE_VECTOR, compactPublicKeyPayload(member.curveId, member.publicKey))
            encodeSized(memberEncoder, UINT16, member.weight.toLong())
            writeSized(members, memberEncoder.toByteArray())
        }
        writeSized(body, members.toByteArray())
        writeSized(encoder, body.toByteArray())
    }

    /** Reads one `AccountId` from [decoder]; the caller checks what follows it. */
    fun decode(decoder: NoritoDecoder): AccountIdController =
        when (val tag = ENUM_TAG.decode(decoder)) {
            SINGLE_CONTROLLER_TAG -> AccountIdController.single(decodeSized(decoder, "single-key controller", BYTE_VECTOR::decode))
            MULTISIG_CONTROLLER_TAG -> AccountIdController.multisig(decodeSized(decoder, "multisig policy", ::decodePolicy))
            else -> throw IllegalArgumentException("Unsupported AccountController tag: $tag")
        }

    /** A bare `AccountId` payload in the layout [flags] select. */
    fun encodePayload(controller: AccountIdController, flags: Int): ByteArray {
        val encoder = NoritoEncoder(flags)
        encode(encoder, controller)
        return encoder.toByteArray()
    }

    /** Reads a bare `AccountId` payload that must end with the account id. */
    fun decodePayload(payload: ByteArray, flags: Int): AccountIdController {
        val decoder = NoritoDecoder(payload, flags)
        val controller = decode(decoder)
        require(decoder.remaining() == 0) { "Trailing bytes after AccountId payload" }
        return controller
    }

    private fun decodePolicy(decoder: NoritoDecoder): MultisigPolicyPayload {
        val version = Math.toIntExact(decodeSized(decoder, "multisig version", UINT8::decode))
        val threshold = Math.toIntExact(decodeSized(decoder, "multisig threshold", UINT16::decode))
        val members = decodeSized(decoder, "multisig members", ::decodeMembers)
        validateMultisigPolicy(version, threshold, members)
        return MultisigPolicyPayload.of(version, threshold, members)
    }

    private fun decodeMembers(decoder: NoritoDecoder): List<MultisigMemberPayload> {
        val count = decoder.readCount()
        // Every member takes at least its length prefix: bound the count before allocating.
        require(count in 0L..decoder.remaining().toLong()) { "Multisig member count exceeds encoded bounds" }
        val members = ArrayList<MultisigMemberPayload>(count.toInt())
        for (index in 0 until count.toInt()) {
            members.add(decodeSized(decoder, "multisig member $index") { member ->
                val publicKey = decodeSized(member, "multisig member $index public key", BYTE_VECTOR::decode)
                val weight = Math.toIntExact(decodeSized(member, "multisig member $index weight", UINT16::decode))
                val key = decodeCompactPublicKeyPayload(publicKey)
                    ?: throw IllegalArgumentException("Invalid multisig member $index public key")
                MultisigMemberPayload(key.curveId, weight, key.keyBytes)
            })
        }
        return members
    }

    /** The policy rules of Rust `MultisigPolicy`, members in strictly ascending canonical key order. */
    private fun validateMultisigPolicy(version: Int, threshold: Int, members: List<MultisigMemberPayload>) {
        require(version == MULTISIG_POLICY_VERSION) { "Invalid multisig policy: unsupported version $version" }
        require(members.isNotEmpty()) { "Invalid multisig policy: zero members" }
        var totalWeight = 0L
        for (member in members) {
            require(member.weight > 0) { "Invalid multisig policy: non-positive weight" }
            require(member.publicKey.isNotEmpty()) { "Invalid multisig policy: empty public key" }
            totalWeight += member.weight
        }
        require(threshold > 0) { "Invalid multisig policy: zero threshold" }
        require(totalWeight >= threshold) { "Invalid multisig policy: threshold exceeds total weight" }
        for (index in 1 until members.size) {
            require(compareMultisigMemberKeys(members[index - 1], members[index]) < 0) {
                "Multisig members must be in canonical key order"
            }
        }
    }

    private fun <T> encodeSized(encoder: NoritoEncoder, adapter: TypeAdapter<T>, value: T) {
        val child = encoder.childEncoder()
        adapter.encode(child, value)
        writeSized(encoder, child.toByteArray())
    }

    private fun writeSized(encoder: NoritoEncoder, payload: ByteArray) {
        encoder.writeLength(payload.size.toLong(), (encoder.flags and NoritoHeader.COMPACT_LEN) != 0)
        encoder.writeBytes(payload)
    }

    private fun <T> decodeSized(decoder: NoritoDecoder, field: String, read: (NoritoDecoder) -> T): T {
        val length = decoder.readLength(decoder.compactLenActive())
        require(length in 0L..Int.MAX_VALUE.toLong()) { "$field payload too large" }
        val child = NoritoDecoder(decoder.readBytes(length.toInt()), decoder.flags)
        val value = read(child)
        require(child.remaining() == 0) { "Trailing bytes after $field payload" }
        return value
    }
}
