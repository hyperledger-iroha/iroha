package org.hyperledger.iroha.sdk.tx

import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.AccountAddressErrorCode
import org.hyperledger.iroha.sdk.address.AccountAddressException
import org.hyperledger.iroha.sdk.address.AccountIdCodec
import org.hyperledger.iroha.sdk.address.AccountIdCommitment
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload
import org.hyperledger.iroha.sdk.address.encodePublicKeyMultihash
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm

/**
 * The controller of a signed object's authority as algorithm-tagged key bytes
 * (`specs/account_id_commitment.md` section 5.2; Rust `iroha_data_model::account::witness`).
 *
 * A transaction carries it as its fourth field, `authority_witness`, outside the signed payload
 * and the transaction hash. It binds an account when the account it builds equals that account
 * byte for byte (section 5.1); [binds] checks that through the SDK's account-ID owner. The
 * algorithm is the `iroha_crypto::Algorithm` wire tag ([SigningAlgorithm.bridgeCode]), never the
 * account curve identifier. Key bytes are the algorithm's canonical public-key payload without an
 * algorithm tag. Construction and decoding check framing and ranges only; the binding check
 * validates the keys.
 */
sealed class AuthorityWitness {

    /**
     * The account this witness builds.
     *
     * @throws AccountAddressException when a key or the policy is malformed, a multisig policy
     *   is not in canonical member order, or the native validator is unavailable
     */
    @Throws(AccountAddressException::class)
    fun account(): AccountAddress = when (this) {
        is Single -> AccountIdCodec.singleKeyAccount(algorithm.wireName, key())
        is Multisig -> AccountIdCodec.multisigAccount(
            version,
            threshold,
            members.map { member ->
                MultisigMemberPayload(curveIdOf(member.algorithm), member.weight, member.key())
            },
        )
    }

    private fun curveIdOf(algorithm: SigningAlgorithm): Int = try {
        AccountIdCommitment.curveIdOf(algorithm.wireName)
    } catch (error: IllegalArgumentException) {
        throw AccountAddressException(AccountAddressErrorCode.UNKNOWN_CURVE, "no account curve for ${algorithm.wireName}")
    }

    /**
     * Whether this witness binds [authority] (section 5.1). A witness whose keys or policy build
     * no account binds nothing.
     *
     * @throws IllegalStateException when the native account validator is unavailable
     */
    fun binds(authority: AccountAddress): Boolean {
        val account = try {
            account()
        } catch (error: AccountAddressException) {
            check(error.code != AccountAddressErrorCode.NATIVE_BRIDGE_UNAVAILABLE) { error.message ?: "native bridge unavailable" }
            return false
        }
        return account.canonicalBytes.contentEquals(authority.canonicalBytes)
    }

    /**
     * Return the Norito JSON form of the transaction witness after binding it to [authority].
     * A fee quote bills the actual transaction controller, even when a different key signs HTTP.
     */
    fun boundJson(authority: String): Map<String, Any> {
        require(binds(AccountIdCodec.parse(authority, null))) {
            "authorityWitness must match unsignedPayload.authority"
        }
        return when (this) {
            is Single -> mapOf(
                "kind" to "Single",
                "payload" to encodePublicKeyMultihash(curveIdOf(algorithm), key()),
            )
            is Multisig -> mapOf(
                "kind" to "Multisig",
                "payload" to mapOf(
                    "version" to version,
                    "threshold" to threshold,
                    "members" to members.map { member ->
                        mapOf(
                            "public_key" to encodePublicKeyMultihash(curveIdOf(member.algorithm), member.key()),
                            "weight" to member.weight,
                        )
                    },
                ),
            )
        }
    }

    /** One key. */
    class Single(
        @JvmField val algorithm: SigningAlgorithm,
        key: ByteArray,
    ) : AuthorityWitness() {
        private val _key: ByteArray = key.copyOf()

        /** The key bytes as carried; [binds] admits them as the algorithm's public-key payload. */
        fun key(): ByteArray = _key.copyOf()

        override fun equals(other: Any?): Boolean =
            other is Single && other.algorithm == algorithm && other._key.contentEquals(_key)

        override fun hashCode(): Int = algorithm.hashCode() * 31 + _key.contentHashCode()

        override fun toString(): String = "AuthorityWitness.Single(${algorithm.wireName}, ${_key.size} key bytes)"
    }

    /**
     * A multisig policy, members in the order encoded. A policy that binds an account lists its
     * members in `MultisigPolicy`'s canonical order (section 3.2), and a bundle entry names a
     * member by its index in that list (section 5.4).
     */
    class Multisig(
        @JvmField val version: Int,
        @JvmField val threshold: Int,
        members: List<AuthorityWitnessMember>,
    ) : AuthorityWitness() {
        private val _members: List<AuthorityWitnessMember> =
            java.util.Collections.unmodifiableList(members.toList())

        init {
            require(version in 0..0xFF) { "multisig witness version must fit in u8" }
            require(threshold in 0..0xFFFF) { "multisig witness threshold must fit in u16" }
        }

        val members: List<AuthorityWitnessMember> get() = _members

        override fun equals(other: Any?): Boolean =
            other is Multisig && other.version == version && other.threshold == threshold && other._members == _members

        override fun hashCode(): Int = (version * 31 + threshold) * 31 + _members.hashCode()

        override fun toString(): String =
            "AuthorityWitness.Multisig(version=$version, threshold=$threshold, ${_members.size} members)"
    }

    companion object {
        /** A single-key witness of [publicKey] under [algorithm]. */
        @JvmStatic
        fun single(algorithm: SigningAlgorithm, publicKey: ByteArray): AuthorityWitness = Single(algorithm, publicKey)

        /** A multisig witness; [members] must already be in canonical order to bind an account. */
        @JvmStatic
        fun multisig(version: Int, threshold: Int, members: List<AuthorityWitnessMember>): AuthorityWitness =
            Multisig(version, threshold, members)
    }
}

/** One member of a multisig [AuthorityWitness]. */
class AuthorityWitnessMember(
    @JvmField val algorithm: SigningAlgorithm,
    key: ByteArray,
    @JvmField val weight: Int,
) {
    private val _key: ByteArray = key.copyOf()

    init {
        require(weight in 0..0xFFFF) { "multisig witness member weight must fit in u16" }
    }

    /** The key bytes as carried; binding admits them as the algorithm's public-key payload. */
    fun key(): ByteArray = _key.copyOf()

    override fun equals(other: Any?): Boolean =
        other is AuthorityWitnessMember &&
            other.algorithm == algorithm &&
            other.weight == weight &&
            other._key.contentEquals(_key)

    override fun hashCode(): Int = (algorithm.hashCode() * 31 + weight) * 31 + _key.contentHashCode()

    override fun toString(): String =
        "AuthorityWitnessMember(${algorithm.wireName}, weight=$weight, ${_key.size} key bytes)"
}
