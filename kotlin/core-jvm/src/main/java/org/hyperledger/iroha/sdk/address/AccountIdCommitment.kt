package org.hyperledger.iroha.sdk.address

import java.io.ByteArrayOutputStream
import org.hyperledger.iroha.sdk.crypto.Blake2b

// Account ID commitments (specs/account_id_commitment.md): every account ID is the fixed
// 50 bytes `header · curve_id · BLAKE2b-384(preimage)` with personalization `iroha:acct:id:v1`.
//
// TODO(account-id cutover): nothing in the SDK uses these types yet. `AccountAddress` still
// encodes the embedded-controller layout, with its greedy numeric sentinel and no resource bound;
// the coordinated cutover (native bridge ABI 34) moves account IDs to [AccountIdBytes] and folds
// this file's section 2.4 text decoder into the single SDK codec.

private const val HEADER_SINGLE_KEY = 0x04
private const val HEADER_MULTISIG = 0x0C
private const val HEADER_PROTOCOL = 0x14
private const val HEADER_VERSION = 0
private const val NORM_VERSION = 2
private const val SINGLE_KEY_TAG = 0x00
private const val SINGLE_KEY_EXTENDED_TAG = 0x02
private const val MULTISIG_TAG = 0x01
private const val MAX_KEY_LENGTH = 0xFFFF
private const val MAX_U16 = 0xFFFF
private const val HEX_DIGITS = "0123456789abcdef"
private const val I105_BASE = 105
private const val I105_CHECKSUM_SYMBOLS = 6
private const val NUMERIC_SENTINEL_PREFIX = "n"
private const val MAX_NUMERIC_SENTINEL_DIGITS = 5

// The longest payload of an ID literal: 60 digits of a protocol ID and the checksum.
private const val LONGEST_ID_PAYLOAD_SYMBOLS = 60 + I105_CHECKSUM_SYMBOLS
private val NAMED_SENTINELS = listOf("sora" to 0x02F1, "test" to 0x0171, "dev" to 0x0000)

/** The class an account ID header names (spec section 2.2). */
enum class AccountIdClass(
    /** The two class bits of the header. */
    @JvmField val bits: Int,
    /** The only valid header byte of this class. */
    @JvmField val header: Int,
) {
    /** One signing key; the curve byte names its algorithm. */
    SINGLE_KEY(0, HEADER_SINGLE_KEY),

    /** A multisig policy; the curve byte is zero. */
    MULTISIG(1, HEADER_MULTISIG),

    /** A keyless protocol identity that can never authorize a signed object. */
    PROTOCOL(2, HEADER_PROTOCOL),
    ;

    internal companion object {
        fun fromBits(bits: Int): AccountIdClass? = entries.firstOrNull { it.bits == bits }
    }
}

/**
 * Rejection of account ID bytes or text, carrying the stable `ERR_*` [code] of spec sections
 * 2.3 and 2.4 (for example `ERR_INVALID_CURVE_BYTE`).
 */
class AccountIdCommitmentException(
    @JvmField val code: String,
    message: String,
) : Exception(message)

/** One multisig member as the account commitment hashes it. */
class AccountIdCommitmentMember(
    /** Canonical algorithm name, for example `ed25519` or `ml-dsa`. */
    @JvmField val algorithm: String,
    publicKey: ByteArray,
    /** Voting weight, 1 to 65,535. */
    @JvmField val weight: Int,
) {
    private val key: ByteArray = publicKey.copyOf()

    init {
        AccountIdCommitment.curveIdOf(algorithm)
        require(key.size <= MAX_KEY_LENGTH) { "public key payload longer than 65,535 bytes" }
        require(weight in 1..MAX_U16) { "multisig member weight must be between 1 and 65,535" }
    }

    /** Key payload without its algorithm tag (the algorithm's canonical public-key bytes). */
    val publicKey: ByteArray get() = key.copyOf()

    internal fun keyBytes(): ByteArray = key

    override fun equals(other: Any?): Boolean =
        other is AccountIdCommitmentMember &&
            algorithm == other.algorithm && weight == other.weight && key.contentEquals(other.key)

    override fun hashCode(): Int = (algorithm.hashCode() * 31 + weight) * 31 + key.contentHashCode()

    override fun toString(): String = "AccountIdCommitmentMember($algorithm, weight=$weight, ${key.size} key bytes)"
}

/**
 * The account commitment function and its preimages (spec section 3).
 *
 * The digest is unkeyed BLAKE2b with a 48-byte output, a zero salt and the personalization
 * [PERSONALIZATION]. Account curve identifiers are not `PublicKey` wire tags (section 3.2).
 */
object AccountIdCommitment {
    /** Length of every account ID. */
    const val ID_LENGTH = 50

    /** Length of the commitment digest. */
    const val DIGEST_LENGTH = 48

    /** Version of the multisig policy payload. */
    const val MULTISIG_POLICY_VERSION = 1

    /**
     * The most symbols (Unicode code points) an I105 payload, the text after its sentinel, may
     * have (section 2.4).
     */
    const val MAX_I105_PAYLOAD_SYMBOLS = 16_384

    private val personalization = "iroha:acct:id:v1".toByteArray(Charsets.US_ASCII)

    /** The BLAKE2b personalization `iroha:acct:id:v1` (16 ASCII bytes). */
    @JvmStatic
    val PERSONALIZATION: ByteArray get() = personalization.copyOf()

    // Spec section 3.2, by canonical algorithm name. Never the `PublicKey` wire tag.
    private val curveIds: Map<String, Int> = linkedMapOf(
        "ed25519" to 0x01,
        "ml-dsa" to 0x02,
        "bls_normal" to 0x03,
        "secp256k1" to 0x04,
        "bls_small" to 0x05,
        "gost3410-2012-256-paramset-a" to 0x0A,
        "gost3410-2012-256-paramset-b" to 0x0B,
        "gost3410-2012-256-paramset-c" to 0x0C,
        "gost3410-2012-512-paramset-a" to 0x0D,
        "gost3410-2012-512-paramset-b" to 0x0E,
        "sm2" to 0x0F,
        "ml-dsa-87" to 0x10,
        "aigis-sig2-sm3" to 0x11,
    )

    /** The account curve identifier of the canonical [algorithm] name. */
    @JvmStatic
    fun curveIdOf(algorithm: String): Int =
        requireNotNull(curveIds[algorithm]) { "unknown canonical signing algorithm: $algorithm" }

    /** The canonical algorithm name of an assigned account curve identifier, else `null`. */
    @JvmStatic
    fun algorithmOfCurveId(curveId: Int): String? = curveIds.entries.firstOrNull { it.value == curveId }?.key

    /** The 48-byte commitment digest of [preimage] (section 3.1). */
    @JvmStatic
    fun digest(preimage: ByteArray): ByteArray = Blake2b.digest(preimage, DIGEST_LENGTH, personalization)

    /**
     * The preimage of a single-key ID: the header `0x04`, then the single-key controller payload
     * with the account curve identifier. The key bytes are hashed, not decoded.
     */
    @JvmStatic
    fun singleKeyPreimage(algorithm: String, publicKey: ByteArray): ByteArray {
        val curve = curveIdOf(algorithm)
        require(publicKey.size <= MAX_KEY_LENGTH) { "public key payload longer than 65,535 bytes" }
        val out = ByteArrayOutputStream(5 + publicKey.size)
        out.write(HEADER_SINGLE_KEY)
        if (publicKey.size <= 0xFF) {
            out.write(SINGLE_KEY_TAG)
            out.write(curve)
            out.write(publicKey.size)
        } else {
            out.write(SINGLE_KEY_EXTENDED_TAG)
            out.write(curve)
            writeU16(out, publicKey.size)
        }
        out.write(publicKey, 0, publicKey.size)
        return out.toByteArray()
    }

    /**
     * The preimage of a multisig ID: the header `0x0C`, then the multisig controller payload over
     * [members] in the order given.
     *
     * The policy must pass the shape rules of `MultisigPolicy::validate_canonical_members`:
     * version 1, 1 to 65,535 members strictly increasing in [canonicalMembers] order (so no key
     * repeats), a threshold of 1 to 65,535 that does not exceed the total weight. Members out of
     * canonical order are refused, so no ID is ever computed over a non-canonical member list.
     */
    @JvmStatic
    fun multisigPreimage(version: Int, threshold: Int, members: List<AccountIdCommitmentMember>): ByteArray {
        require(version == MULTISIG_POLICY_VERSION) { "unsupported multisig policy version: $version" }
        require(members.size in 1..MAX_U16) { "multisig policy must have 1 to 65,535 members" }
        var totalWeight = 0L
        for (index in members.indices) {
            if (index > 0) {
                require(compareMembers(members[index - 1], members[index]) < 0) {
                    "multisig members are not in canonical order or repeat a key"
                }
            }
            totalWeight += members[index].weight
        }
        require(threshold in 1..MAX_U16) { "multisig threshold must be between 1 and 65,535" }
        require(threshold <= totalWeight) { "multisig threshold exceeds the total member weight" }

        val out = ByteArrayOutputStream()
        out.write(HEADER_MULTISIG)
        out.write(MULTISIG_TAG)
        out.write(version)
        writeU16(out, threshold)
        writeU16(out, members.size)
        for (member in members) {
            val key = member.keyBytes()
            out.write(curveIdOf(member.algorithm))
            writeU16(out, member.weight)
            writeU16(out, key.size)
            out.write(key, 0, key.size)
        }
        return out.toByteArray()
    }

    /**
     * The preimage of a protocol ID: the header `0x14`, the framed [domain], the field count and
     * the framed [fields], where a frame is `len:u64 BE · bytes`.
     *
     * [domain] must be one of the versioned constants of the data model's protocol-domain
     * registry (`iroha_data_model::account::protocol_domains`).
     */
    @JvmStatic
    fun protocolPreimage(domain: ByteArray, fields: List<ByteArray>): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(HEADER_PROTOCOL)
        writeFrame(out, domain)
        writeU64(out, fields.size.toLong())
        for (field in fields) writeFrame(out, field)
        return out.toByteArray()
    }

    /**
     * Returns [members] in `MultisigPolicy` canonical order: ascending by the algorithm's
     * canonical name in ASCII bytes (a name sorts before any longer name it prefixes), then by
     * key bytes. `PublicKey` wire-tag order differs and must not be used.
     */
    @JvmStatic
    fun canonicalMembers(members: List<AccountIdCommitmentMember>): List<AccountIdCommitmentMember> =
        members.sortedWith(Comparator(::compareMembers))

    private fun compareMembers(left: AccountIdCommitmentMember, right: AccountIdCommitmentMember): Int {
        val byName = compareUnsigned(
            left.algorithm.toByteArray(Charsets.US_ASCII),
            right.algorithm.toByteArray(Charsets.US_ASCII),
        )
        return if (byName != 0) byName else compareUnsigned(left.keyBytes(), right.keyBytes())
    }

    internal fun compareUnsigned(left: ByteArray, right: ByteArray): Int {
        val shared = minOf(left.size, right.size)
        for (index in 0 until shared) {
            val difference = (left[index].toInt() and 0xFF) - (right[index].toInt() and 0xFF)
            if (difference != 0) return difference
        }
        return left.size - right.size
    }

    private fun writeU16(out: ByteArrayOutputStream, value: Int) {
        out.write((value ushr 8) and 0xFF)
        out.write(value and 0xFF)
    }

    private fun writeU64(out: ByteArrayOutputStream, value: Long) {
        for (shift in 56 downTo 0 step 8) out.write(((value ushr shift) and 0xFF).toInt())
    }

    private fun writeFrame(out: ByteArrayOutputStream, bytes: ByteArray) {
        writeU64(out, bytes.size.toLong())
        out.write(bytes, 0, bytes.size)
    }
}

/**
 * The 50 bytes of an account ID (spec section 2.2), accepted by the section 2.3 parser.
 *
 * Ordering is the lexicographic order of the bytes, so single-key IDs sort before multisig IDs,
 * which sort before protocol IDs.
 */
class AccountIdBytes private constructor(private val id: ByteArray) : Comparable<AccountIdBytes> {

    /** The ID bytes. */
    val bytes: ByteArray get() = id.copyOf()

    /** The class named by the header. */
    val accountClass: AccountIdClass get() = checkNotNull(AccountIdClass.fromBits((id[0].toInt() shr 3) and 0b11))

    /** The clear curve byte of a single-key ID; `null` for other classes. */
    val curveId: Int? get() = if (accountClass == AccountIdClass.SINGLE_KEY) id[1].toInt() and 0xFF else null

    /**
     * The canonical algorithm name of a single-key ID's curve byte; `null` for other classes and
     * for a curve byte no algorithm has (such an ID parses, section 2.3).
     */
    fun singleKeyAlgorithm(): String? = curveId?.let(AccountIdCommitment::algorithmOfCurveId)

    /** The commitment digest, the last 48 bytes. */
    fun digest(): ByteArray = id.copyOfRange(2, AccountIdCommitment.ID_LENGTH)

    /** The canonical hex form: `0x` and 100 lowercase hex digits. */
    fun canonicalHex(): String = buildString(2 + 2 * id.size) {
        append("0x")
        for (byte in id) {
            append(HEX_DIGITS[(byte.toInt() shr 4) and 0x0F])
            append(HEX_DIGITS[byte.toInt() and 0x0F])
        }
    }

    /**
     * The I105 literal for [discriminant] (section 2.4), written with the SDK's existing I105
     * codec. Single-key and multisig literals have 59 digits, protocol literals 60.
     */
    fun toI105(discriminant: Int): String {
        require(discriminant in 0..MAX_U16) { "chain discriminant must be between 0 and 65,535" }
        return encodeI105(discriminant, id)
    }

    override fun compareTo(other: AccountIdBytes): Int = AccountIdCommitment.compareUnsigned(id, other.id)

    override fun equals(other: Any?): Boolean = other is AccountIdBytes && id.contentEquals(other.id)

    override fun hashCode(): Int = id.contentHashCode()

    override fun toString(): String = "AccountIdBytes(${canonicalHex()})"

    companion object {
        /** The ID of the single key [publicKey] of the canonical [algorithm] name. */
        @JvmStatic
        fun singleKey(algorithm: String, publicKey: ByteArray): AccountIdBytes {
            val preimage = AccountIdCommitment.singleKeyPreimage(algorithm, publicKey)
            return assemble(AccountIdClass.SINGLE_KEY, AccountIdCommitment.curveIdOf(algorithm), preimage)
        }

        /** The ID of a multisig policy; [members] must be in canonical order. */
        @JvmStatic
        fun multisig(version: Int, threshold: Int, members: List<AccountIdCommitmentMember>): AccountIdBytes {
            val preimage = AccountIdCommitment.multisigPreimage(version, threshold, members)
            return assemble(AccountIdClass.MULTISIG, 0, preimage)
        }

        /** The protocol ID derived from a registry [domain] and its [fields]. */
        @JvmStatic
        fun protocol(domain: ByteArray, fields: List<ByteArray>): AccountIdBytes =
            assemble(AccountIdClass.PROTOCOL, 0, AccountIdCommitment.protocolPreimage(domain, fields))

        /**
         * Parses exactly one ID (section 2.3). Checks, in order: empty input; the header's
         * extension bit, class, version and normalization version; the length; the curve byte.
         * Nothing else is read: any non-zero curve byte of a single-key ID parses.
         */
        @JvmStatic
        @Throws(AccountIdCommitmentException::class)
        fun parse(bytes: ByteArray): AccountIdBytes {
            if (bytes.isEmpty()) throw refusal("ERR_INVALID_LENGTH", "account ID is empty")
            val accountClass = headerClass(bytes[0].toInt() and 0xFF)
            if (bytes.size != AccountIdCommitment.ID_LENGTH) {
                throw refusal("ERR_INVALID_LENGTH", "account ID must be 50 bytes, found ${bytes.size}")
            }
            val curve = bytes[1].toInt() and 0xFF
            if ((accountClass == AccountIdClass.SINGLE_KEY) == (curve == 0)) {
                throw refusal("ERR_INVALID_CURVE_BYTE", "invalid curve byte $curve for class $accountClass")
            }
            return AccountIdBytes(bytes.copyOf())
        }

        /**
         * Parses the canonical hex form (`0x` and lowercase hex), then the bytes. Only a form of
         * exactly 100 digits is decoded; any other digit count gives the parser's error for that
         * many bytes: empty input, then the header byte, then the length.
         */
        @JvmStatic
        @Throws(AccountIdCommitmentException::class)
        fun fromCanonicalHex(text: String): AccountIdBytes {
            if (!text.startsWith("0x")) throw refusal("ERR_INVALID_HEX_ADDRESS", "canonical hex must start with 0x")
            val digits = text.substring(2)
            if (digits.length % 2 != 0 || digits.any { HEX_DIGITS.indexOf(it) < 0 }) {
                throw refusal("ERR_INVALID_HEX_ADDRESS", "canonical hex must be an even count of lowercase hex digits")
            }
            if (digits.length != 2 * AccountIdCommitment.ID_LENGTH) {
                if (digits.isEmpty()) throw refusal("ERR_INVALID_LENGTH", "account ID is empty")
                headerClass(hexByte(digits, 0))
                throw refusal("ERR_INVALID_LENGTH", "account ID must be 50 bytes, found ${digits.length / 2}")
            }
            return parse(ByteArray(AccountIdCommitment.ID_LENGTH) { hexByte(digits, 2 * it).toByte() })
        }

        /**
         * Parses an I105 literal under the chain sentinel it carries (section 2.4) and returns the
         * chain discriminant and the ID. A numeric sentinel (`n<decimal>`) is read with each
         * canonical sentinel of one to five digits. Every reading whose payload is no longer than
         * an ID literal's (66 symbols) is converted to bytes; of the longer readings only the
         * first that passes the alphabet and length checks is. Two readings that both give an ID
         * are refused with `ERR_UNSUPPORTED_ADDRESS_FORMAT`. Symbols are Unicode code points.
         *
         * Errors: the text errors of section 2.4 (resource bound, alphabet, length, checksum,
         * sentinel) or the parser's errors for the decoded bytes. For a numeric sentinel, the
         * first parser error of a converted reading, else the first reading's text error.
         */
        @JvmStatic
        @Throws(AccountIdCommitmentException::class)
        fun fromI105(literal: String): I105AccountId = AccountIdI105Text.decode(literal, null)

        /**
         * Parses an I105 literal that must carry the sentinel of [expectedDiscriminant]. As
         * [fromI105], except that for a numeric sentinel the reading under [expectedDiscriminant],
         * when the literal carries it, is the one long reading converted, and its text error is
         * reported first. A valid literal of another chain is refused with
         * `ERR_UNEXPECTED_NETWORK_PREFIX`; the prefix is compared only after the literal decodes.
         */
        @JvmStatic
        @Throws(AccountIdCommitmentException::class)
        fun fromI105ForDiscriminant(literal: String, expectedDiscriminant: Int): AccountIdBytes {
            require(expectedDiscriminant in 0..MAX_U16) { "chain discriminant must be between 0 and 65,535" }
            val decoded = AccountIdI105Text.decode(literal, expectedDiscriminant)
            if (decoded.discriminant != expectedDiscriminant) {
                throw refusal(
                    "ERR_UNEXPECTED_NETWORK_PREFIX",
                    "expected chain discriminant $expectedDiscriminant, found ${decoded.discriminant}",
                )
            }
            return decoded.id
        }

        private fun assemble(accountClass: AccountIdClass, curve: Int, preimage: ByteArray): AccountIdBytes {
            val id = ByteArray(AccountIdCommitment.ID_LENGTH)
            id[0] = accountClass.header.toByte()
            id[1] = curve.toByte()
            AccountIdCommitment.digest(preimage).copyInto(id, 2)
            return AccountIdBytes(id)
        }

        // Section 2.3 steps on the header byte: extension bit, class, version, normalization version.
        private fun headerClass(header: Int): AccountIdClass {
            if (header and 1 != 0) {
                throw refusal("ERR_UNEXPECTED_EXTENSION_FLAG", "account ID header sets the extension flag")
            }
            val classBits = (header shr 3) and 0b11
            val accountClass = AccountIdClass.fromBits(classBits)
                ?: throw refusal("ERR_UNKNOWN_ADDRESS_CLASS", "unknown account ID class: $classBits")
            val version = header ushr 5
            if (version != HEADER_VERSION) {
                throw refusal("ERR_INVALID_HEADER_VERSION", "unsupported account ID header version: $version")
            }
            val normVersion = (header shr 1) and 0b11
            if (normVersion != NORM_VERSION) {
                throw refusal("ERR_INVALID_NORM_VERSION", "unsupported account ID normalization version: $normVersion")
            }
            return accountClass
        }

        private fun hexByte(digits: String, offset: Int): Int =
            (HEX_DIGITS.indexOf(digits[offset]) shl 4) or HEX_DIGITS.indexOf(digits[offset + 1])

        private fun refusal(code: String, message: String) = AccountIdCommitmentException(code, message)
    }
}

/** An account ID and the chain discriminant its I105 literal's sentinel names. */
class I105AccountId internal constructor(
    /** The chain discriminant, 0 to 65,535. */
    @JvmField val discriminant: Int,
    /** The ID. */
    @JvmField val id: AccountIdBytes,
) {
    override fun equals(other: Any?): Boolean =
        other is I105AccountId && other.discriminant == discriminant && other.id == id

    override fun hashCode(): Int = discriminant * 31 + id.hashCode()

    override fun toString(): String = "I105AccountId($discriminant, $id)"
}

/** What one reading of a numeric-sentinel literal gives: its ID, or why none. */
internal sealed class NumericReading {
    /** The payload decodes and the parser accepts its bytes. */
    class Id(val id: AccountIdBytes) : NumericReading()

    /** The payload decodes, and the parser refuses its bytes. */
    class Refused(val error: AccountIdCommitmentException) : NumericReading()

    /** The payload does not decode. */
    class Undecodable(val error: AccountIdCommitmentException) : NumericReading()

    /** A payload longer than any ID literal's that was not converted. */
    object Unread : NumericReading()
}

/** One reading of a numeric-sentinel literal: the sentinel's discriminant and what it gives. */
internal class NumericCandidate(val discriminant: Int, val reading: NumericReading)

/** The section 2.4 I105 text decoder of [AccountIdBytes], after the Rust reference. */
internal object AccountIdI105Text {
    private class Sentinel(val discriminant: Int, val payload: String)

    private class PayloadCheck(val symbols: Int, val error: AccountIdCommitmentException?)

    /** Decodes [literal]. For a numeric sentinel, [expected] selects the reading converted first. */
    fun decode(literal: String, expected: Int?): I105AccountId {
        for ((name, discriminant) in NAMED_SENTINELS) {
            if (literal.startsWith(name)) {
                return I105AccountId(discriminant, AccountIdBytes.parse(decodePayload(literal.substring(name.length))))
            }
        }
        if (!literal.startsWith(NUMERIC_SENTINEL_PREFIX)) {
            throw refusal("ERR_MISSING_I105_SENTINEL", "I105 literal has no sentinel")
        }
        return decodeNumeric(literal.substring(NUMERIC_SENTINEL_PREFIX.length), expected)
    }

    /**
     * The checks that need no base conversion, in order: the resource bound, the alphabet and
     * the minimum length. Returns the symbol count.
     */
    fun checkPayload(payload: String): Int {
        val symbols = payload.codePointCount(0, payload.length)
        if (symbols > AccountIdCommitment.MAX_I105_PAYLOAD_SYMBOLS) {
            throw refusal(
                "ERR_DECODE_RESOURCE_LIMIT",
                "I105 payload has $symbols symbols, more than ${AccountIdCommitment.MAX_I105_PAYLOAD_SYMBOLS}",
            )
        }
        forEachSymbol(payload) { symbol ->
            if (lookupI105Digit(symbol) == null) throw refusal("ERR_INVALID_I105_CHAR", "invalid I105 symbol: $symbol")
        }
        if (symbols <= I105_CHECKSUM_SYMBOLS) throw refusal("ERR_I105_TOO_SHORT", "I105 literal is too short")
        return symbols
    }

    /** Bytes of an I105 payload (digits, then checksum) whose checksum matches; not yet parsed. */
    fun decodePayload(payload: String): ByteArray {
        val symbols = checkPayload(payload)
        val digits = IntArray(symbols)
        var position = 0
        forEachSymbol(payload) { symbol -> digits[position++] = checkNotNull(lookupI105Digit(symbol)) }
        val body = symbols - I105_CHECKSUM_SYMBOLS
        val bytes = bytesOfBase105(digits.copyOf(body))
        val checksum = i105ChecksumDigits(bytes)
        if (!checksum.contentEquals(digits.copyOfRange(body, symbols))) {
            throw refusal("ERR_CHECKSUM_MISMATCH", "I105 checksum mismatch")
        }
        return bytes
    }

    /**
     * Reads [rest], the text after `n`, under each canonical sentinel of one to five digits
     * (shortest first, so longest payload first) and resolves the readings. The resource bound is
     * checked on every reading before any conversion. Each payload no longer than an ID literal's
     * is converted. Of the longer ones only one is: the reading under [expected] when there is
     * one, otherwise the first that passes the alphabet and length checks.
     */
    private fun decodeNumeric(rest: String, expected: Int?): I105AccountId {
        val candidates = (1..MAX_NUMERIC_SENTINEL_DIGITS).map { numericSentinel(rest, it) }
        val checks = candidates.map { candidate ->
            candidate?.let {
                try {
                    PayloadCheck(checkPayload(it.payload), null)
                } catch (error: AccountIdCommitmentException) {
                    PayloadCheck(0, error)
                }
            }
        }
        checks.forEach { check ->
            val error = check?.error
            if (error != null && error.code == "ERR_DECODE_RESOURCE_LIMIT") throw error
        }
        val long = { index: Int ->
            val check = checks[index]
            check != null && check.error == null && check.symbols > LONGEST_ID_PAYLOAD_SYMBOLS
        }
        val preferred = candidates.indices.firstOrNull { index ->
            expected != null && candidates[index]?.discriminant == expected
        }
        val convertedLong = preferred?.takeIf(long) ?: candidates.indices.firstOrNull(long)
        val readings = candidates.mapIndexed { index, candidate ->
            if (candidate == null) return@mapIndexed null
            val error = checkNotNull(checks[index]).error
            val reading = when {
                error != null -> NumericReading.Undecodable(error)
                long(index) && index != convertedLong -> NumericReading.Unread
                else -> read(candidate.payload)
            }
            NumericCandidate(candidate.discriminant, reading)
        }
        return resolveNumericReadings(readings, expected)
    }

    private fun read(payload: String): NumericReading {
        val bytes = try {
            decodePayload(payload)
        } catch (error: AccountIdCommitmentException) {
            return NumericReading.Undecodable(error)
        }
        return try {
            NumericReading.Id(AccountIdBytes.parse(bytes))
        } catch (error: AccountIdCommitmentException) {
            NumericReading.Refused(error)
        }
    }

    /**
     * The result of a numeric-sentinel literal's readings, shortest sentinel first: its one ID;
     * two IDs are ambiguous; otherwise the text error of the reading under [expected], the first
     * parser error, the first text error.
     */
    fun resolveNumericReadings(readings: List<NumericCandidate?>, expected: Int?): I105AccountId {
        val present = readings.filterNotNull()
        var decoded: I105AccountId? = null
        for (entry in present) {
            val reading = entry.reading
            if (reading is NumericReading.Id) {
                if (decoded != null) {
                    throw refusal("ERR_UNSUPPORTED_ADDRESS_FORMAT", "I105 literal reads as an ID under two sentinels")
                }
                decoded = I105AccountId(entry.discriminant, reading.id)
            }
        }
        if (decoded != null) return decoded
        val preferred = present.firstOrNull { expected != null && it.discriminant == expected }?.reading
        if (preferred is NumericReading.Undecodable) throw preferred.error
        present.firstNotNullOfOrNull { (it.reading as? NumericReading.Refused)?.error }?.let { throw it }
        present.firstNotNullOfOrNull { (it.reading as? NumericReading.Undecodable)?.error }?.let { throw it }
        throw refusal("ERR_MISSING_I105_SENTINEL", "I105 literal has no sentinel")
    }

    /**
     * Bytes of base-105 [digits], with one zero byte per leading zero digit. The number is kept
     * in little-endian 32-bit limbs, as the Rust reference keeps it; each digit adds at most 6.72
     * bits, so a quarter of a limb per digit suffices.
     */
    fun bytesOfBase105(digits: IntArray): ByteArray {
        var zeros = 0
        while (zeros < digits.size && digits[zeros] == 0) zeros++
        val limbs = IntArray((digits.size - zeros) / 4 + 1)
        var used = 0
        for (position in zeros until digits.size) {
            var carry = digits[position].toLong()
            for (limb in 0 until used) {
                val value = (limbs[limb].toLong() and 0xFFFF_FFFFL) * I105_BASE + carry
                limbs[limb] = value.toInt()
                carry = value ushr 32
            }
            if (carry != 0L) limbs[used++] = carry.toInt()
        }
        val out = ByteArrayOutputStream(zeros + 4 * used)
        repeat(zeros) { out.write(0) }
        var leading = true
        for (limb in used - 1 downTo 0) {
            for (shift in intArrayOf(24, 16, 8, 0)) {
                val byte = (limbs[limb] ushr shift) and 0xFF
                if (leading && byte == 0) continue
                leading = false
                out.write(byte)
            }
        }
        return out.toByteArray()
    }

    /** A canonical numeric sentinel of [digits] decimal digits at the start of [rest]. */
    private fun numericSentinel(rest: String, digits: Int): Sentinel? {
        if (rest.length < digits || (0 until digits).any { rest[it] !in '0'..'9' }) return null
        val text = rest.substring(0, digits)
        val discriminant = text.toInt()
        // A leading zero, or a named chain spelled as a number, is not canonical.
        if (discriminant > MAX_U16 || sentinelOf(discriminant) != NUMERIC_SENTINEL_PREFIX + text) return null
        return Sentinel(discriminant, rest.substring(digits))
    }

    private fun sentinelOf(discriminant: Int): String =
        NAMED_SENTINELS.firstOrNull { it.second == discriminant }?.first ?: "$NUMERIC_SENTINEL_PREFIX$discriminant"

    private inline fun forEachSymbol(payload: String, action: (String) -> Unit) {
        var index = 0
        while (index < payload.length) {
            val codePoint = payload.codePointAt(index)
            action(String(Character.toChars(codePoint)))
            index += Character.charCount(codePoint)
        }
    }

    private fun refusal(code: String, message: String) = AccountIdCommitmentException(code, message)
}
