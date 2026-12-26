package org.hyperledger.iroha.sdk.address

import org.hyperledger.iroha.sdk.norito.NoritoAdapters
import org.hyperledger.iroha.sdk.norito.NoritoDecoder
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.TypeAdapter

/**
 * The one owner of the account-id wire form and of every read out of an account id: its
 * canonical I105 text, its class and, for a single-key id, its curve. The transaction payload
 * codec and the instruction wire encoders call this object; none of them writes or reads an
 * account id itself.
 *
 * An `AccountId` is the 50 bytes of `specs/account_id_commitment.md` section 2.2. Its Norito
 * payload is exactly the payload of a `Vec<u8>` holding those bytes (section 2.3): the count
 * (`0x32`; a little-endian `u64` in both minor-0 layouts, a varint in the dense layout), then the
 * raw bytes. The id holds no key or policy, so nothing here returns one.
 */
internal object AccountIdCodec {
    private val ID_BYTES: TypeAdapter<ByteArray> = NoritoAdapters.rawByteVecAdapter()

    /**
     * The account a canonical I105 literal names, checked by the native validator; with a
     * [chainDiscriminant] the literal must name that chain.
     */
    fun parse(literal: String, chainDiscriminant: Int?): AccountAddress =
        AccountAddress.parseEncoded(literal, chainDiscriminant)

    /** Reads canonical I105 text before encoding a transaction or instruction field. */
    @JvmStatic
    fun parseField(literal: String, chain: Int?): AccountAddress = try {
        parse(requireCanonicalI105Address(literal, "accountId"), chain)
    } catch (error: AccountAddressException) {
        throw IllegalArgumentException("Invalid account ID for the requested chain", error)
    }

    /** Renders a decoded field with the explicit enclosing chain discriminant. */
    @JvmStatic
    fun renderField(account: AccountAddress, chain: Int): String = try {
        account.toI105(chain)
    } catch (error: AccountAddressException) {
        throw IllegalArgumentException("Invalid AccountId payload", error)
    }

    /** The class [account]'s header names (section 2.2). */
    fun accountClass(account: AccountAddress): AccountIdClass = account.idBytes.accountClass

    /**
     * The canonical algorithm name of a single-key [account]'s clear curve byte, or null for a
     * multisig or protocol account or an unassigned curve (sections 2.2 and 6.3).
     */
    fun singleKeyAlgorithm(account: AccountAddress): String? = account.idBytes.singleKeyAlgorithm()

    /**
     * The account one key controls: the account a single-key witness builds
     * (`specs/account_id_commitment.md` section 5.1). [algorithm] is the canonical algorithm
     * name and [publicKey] the canonical key payload, admitted by the native validator.
     */
    @Throws(AccountAddressException::class)
    fun singleKeyAccount(algorithm: String, publicKey: ByteArray): AccountAddress =
        AccountAddress.fromAccount(publicKey, algorithm)

    /**
     * Whether [publicKey] of the canonical [algorithm] is the single key [account] commits to.
     * A key that does not admit binds nothing.
     */
    @Throws(AccountAddressException::class)
    fun bindsSingleKey(account: AccountAddress, algorithm: String, publicKey: ByteArray): Boolean {
        if (singleKeyAlgorithm(account) != algorithm) return false
        return singleKeyAccount(algorithm, publicKey) == account
    }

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

    /** Writes [account] as an `AccountId` in [encoder]'s layout. */
    fun encode(encoder: NoritoEncoder, account: AccountAddress) {
        ID_BYTES.encode(encoder, account.canonicalBytes)
    }

    /**
     * Reads one `AccountId` from [decoder]; the caller checks what follows it. Any count other
     * than 50 gets the section 2.3 parser's error for the counted bytes.
     */
    fun decode(decoder: NoritoDecoder): AccountAddress {
        val bytes = ID_BYTES.decode(decoder)
        return try {
            AccountAddress.fromCanonicalBytes(bytes)
        } catch (error: AccountAddressException) {
            throw IllegalArgumentException("Invalid AccountId payload: ${error.message}", error)
        }
    }

    /** A bare `AccountId` payload in the layout [flags] select. */
    @JvmStatic
    fun encodePayload(account: AccountAddress, flags: Int): ByteArray {
        val encoder = NoritoEncoder(flags)
        encode(encoder, account)
        return encoder.toByteArray()
    }

    /** Reads a bare `AccountId` payload that must end with the account id. */
    @JvmStatic
    fun decodePayload(payload: ByteArray, flags: Int): AccountAddress {
        val decoder = NoritoDecoder(payload, flags)
        val account = decode(decoder)
        require(decoder.remaining() == 0) { "Trailing bytes after AccountId payload" }
        return account
    }
}
