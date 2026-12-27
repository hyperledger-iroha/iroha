package org.hyperledger.iroha.sdk.address

import org.hyperledger.iroha.sdk.crypto.Ed25519PublicKeyAdmission
import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKeyAdmission

private const val I105_WARNING =
    "i105 addresses use the canonical I105 alphabet: Base58 plus the 47 half-width katakana from the Iroha poem. " +
        "Render and validate them with the intended chain discriminant."
private const val I105_DISCRIMINANT_MAX = 0xFFFF
private const val I105_DISCRIMINANT_SORA = 0x02F1
private const val I105_DISCRIMINANT_TEST = 0x0171
private const val I105_DISCRIMINANT_DEV = 0x0000
private const val I105_CHECKSUM_LEN = 6
private const val BECH32M_CONST = 0x2bc830a3
private const val MAX_MULTISIG_MEMBERS = 0xFFFF
private const val MAX_U16 = 0xFFFF
private const val I105_SENTINEL_SORA = "sora"
private const val I105_SENTINEL_TEST = "test"
private const val I105_SENTINEL_DEV = "dev"
private const val I105_SENTINEL_NUMERIC_PREFIX = "n"
private val BASE58_ALPHABET =
    "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz".map { it.toString() }.toTypedArray()
private val IROHA_POEM_KANA_HALFWIDTH = arrayOf(
    "ｲ", "ﾛ", "ﾊ", "ﾆ", "ﾎ", "ﾍ", "ﾄ", "ﾁ", "ﾘ", "ﾇ", "ﾙ", "ｦ", "ﾜ", "ｶ", "ﾖ", "ﾀ",
    "ﾚ", "ｿ", "ﾂ", "ﾈ", "ﾅ", "ﾗ", "ﾑ", "ｳ", "ヰ", "ﾉ", "ｵ", "ｸ", "ﾔ", "ﾏ", "ｹ", "ﾌ",
    "ｺ", "ｴ", "ﾃ", "ｱ", "ｻ", "ｷ", "ﾕ", "ﾒ", "ﾐ", "ｼ", "ヱ", "ﾋ", "ﾓ", "ｾ", "ｽ",
)
private val I105_ALPHABET = BASE58_ALPHABET + IROHA_POEM_KANA_HALFWIDTH


internal fun lookupI105Digit(symbol: String): Int? {
    val canonicalIndex = I105_ALPHABET.indexOf(symbol)
    if (canonicalIndex >= 0) {
        return canonicalIndex
    }
    return null
}

/**
 * An account ID: the fixed 50 bytes `header · curve_id · BLAKE2b-384` of
 * `specs/account_id_commitment.md` section 2.2, held as [AccountIdBytes].
 *
 * The ID commits to its controller and holds no key or policy: only the class (header byte) and,
 * for a single-key ID, the curve byte are read out of it. Code that needs the controller takes
 * the key or policy it holds or that the signed object carries, and checks it against the ID by
 * rebuilding the ID ([fromAccount], [fromMultisigPolicy]).
 *
 * Every instance passed the section 2.3 parser and the native account-ID validator.
 */
class AccountAddress private constructor(private val id: AccountIdBytes) {

    init {
        AccountAddressNative.validateCanonical(id.bytes)
    }

    /** The 50 ID bytes. */
    val canonicalBytes: ByteArray get() = id.bytes

    /** The ID as [AccountIdBytes]. */
    val idBytes: AccountIdBytes get() = id

    /** The canonical hex form: `0x` and 100 lowercase hex digits. */
    fun canonicalHex(): String = id.canonicalHex()

    @Throws(AccountAddressException::class)
    fun toI105(prefix: Int): String = encodeI105(prefix, id.bytes)

    @Throws(AccountAddressException::class)
    fun toI105Default(): String = toI105(DEFAULT_I105_DISCRIMINANT)

    @Throws(AccountAddressException::class)
    fun displayFormats(): DisplayFormats = displayFormats(DEFAULT_I105_DISCRIMINANT)

    @Throws(AccountAddressException::class)
    fun displayFormats(discriminant: Int): DisplayFormats {
        val i105 = toI105(discriminant)
        return DisplayFormats(i105, discriminant, I105_WARNING)
    }

    override fun equals(other: Any?): Boolean = other is AccountAddress && other.id == id

    override fun hashCode(): Int = id.hashCode()

    companion object {
        const val DEFAULT_I105_DISCRIMINANT = 753

        @JvmStatic
        fun i105WarningMessage(): String = I105_WARNING

        /**
         * The account [publicKey] controls alone: the single-key commitment of section 3.2.
         * The key is admitted first, locally and through the native admission export.
         */
        @JvmStatic
        @Throws(AccountAddressException::class)
        fun fromAccount(
            publicKey: ByteArray,
            algorithm: String,
        ): AccountAddress {
            val curveId = curveIdForAlgorithm(algorithm).toInt() and 0xFF
            val ownedKey = publicKey.copyOf()
            admitControllerKey(curveId, ownedKey)
            return AccountAddress(AccountIdBytes.singleKey(algorithm, ownedKey))
        }

        /**
         * The account of a V1 multisig policy: the multisig commitment of section 3.2 over the
         * members sorted into `MultisigPolicy` canonical order (algorithm name, then key bytes),
         * without changing caller members or their weights. Invalid V1 policies and duplicate
         * keys are rejected before any key is admitted; then every member key is admitted.
         */
        @JvmStatic
        @Throws(AccountAddressException::class)
        fun fromMultisigPolicy(policy: MultisigPolicyPayload): AccountAddress {
            if (policy.version != 1 || policy.threshold !in 1..MAX_U16) {
                throw AccountAddressException(
                    AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                    "InvalidMultisigPolicy: expected version 1 and a nonzero u16 threshold",
                )
            }
            val members = policy.members
            if (members.isEmpty()) {
                throw AccountAddressException(
                    AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                    "InvalidMultisigPolicy: zero members",
                )
            }
            if (members.size > MAX_MULTISIG_MEMBERS) {
                throw AccountAddressException(
                    AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                    "InvalidMultisigPolicy: too many members (${members.size})",
                )
            }

            var totalWeight = 0L
            for (member in members) {
                if (member.weight <= 0) {
                    throw AccountAddressException(
                        AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                        "InvalidMultisigPolicy: non-positive weight",
                    )
                }
                if (member.weight > MAX_U16) {
                    throw AccountAddressException(
                        AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                        "InvalidMultisigPolicy: weight too large",
                    )
                }
                ensureKnownCurve(member.curveId, "curve id ${member.curveId}")
                if (member.publicKey.isEmpty()) {
                    throw AccountAddressException(
                        AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                        "InvalidMultisigPolicy: invalid key length",
                    )
                }
                if (member.publicKey.size > MAX_U16) {
                    throw AccountAddressException(
                        AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                        "InvalidMultisigPolicy: key too long",
                    )
                }
                totalWeight += member.weight
            }
            if (totalWeight < policy.threshold) {
                throw AccountAddressException(
                    AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                    "InvalidMultisigPolicy: threshold exceeds total weight",
                )
            }
            val sortedMembers = members.sortedWith(::compareMultisigMemberKeys)
            for (index in 1 until sortedMembers.size) {
                if (compareMultisigMemberKeys(sortedMembers[index - 1], sortedMembers[index]) == 0) {
                    throw AccountAddressException(
                        AccountAddressErrorCode.INVALID_MULTISIG_POLICY,
                        "InvalidMultisigPolicy: duplicate member",
                    )
                }
            }
            // Policy shape first, then the more expensive key admission.
            for (member in sortedMembers) admitControllerKey(member.curveId, member.publicKey)
            val commitmentMembers = sortedMembers.map { member ->
                AccountIdCommitmentMember(
                    checkNotNull(algorithmForCurveId(member.curveId)),
                    member.publicKey,
                    member.weight,
                )
            }
            return AccountAddress(AccountIdBytes.multisig(policy.version, policy.threshold, commitmentMembers))
        }

        /** The account of exactly 50 ID bytes the section 2.3 parser accepts. */
        @JvmStatic
        @Throws(AccountAddressException::class)
        fun fromCanonicalBytes(canonical: ByteArray): AccountAddress =
            AccountAddress(commitmentCall { AccountIdBytes.parse(canonical) })

        @JvmStatic
        @Throws(AccountAddressException::class)
        fun fromI105(encoded: String, expectedDiscriminant: Int?): AccountAddress {
            requireExactAccountLiteral(encoded)
            val expected = expectedDiscriminant?.let { normalizeI105Discriminant(it, "expected i105 discriminant") }
            val discriminant: Int
            val id: AccountIdBytes
            if (expected == null) {
                val decoded = commitmentCall { AccountIdBytes.fromI105(encoded) }
                discriminant = decoded.discriminant
                id = decoded.id
            } else {
                discriminant = expected
                id = commitmentCall { AccountIdBytes.fromI105ForDiscriminant(encoded, expected) }
            }
            val address = AccountAddress(id)
            ensureCanonicalI105Literal(encoded, discriminant, address)
            return address
        }

        @JvmStatic
        @Throws(AccountAddressException::class)
        fun parseEncoded(input: String, expectedPrefix: Int?): AccountAddress {
            requireExactAccountLiteral(input)
            val trimmed = input.trim()
            if (trimmed.isEmpty()) {
                throw AccountAddressException(
                    AccountAddressErrorCode.INVALID_LENGTH, "address string is empty",
                )
            }
            if (trimmed.contains("@")) {
                throw AccountAddressException(
                    AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
                    "account address literals must not include @domain; use canonical I105 form",
                )
            }
            if (trimmed.startsWith("0x") || trimmed.startsWith("0X")) {
                throw AccountAddressException(
                    AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
                    "canonical hex account addresses are not accepted; use canonical I105 form",
                )
            }
            return fromI105(trimmed, expectedPrefix)
        }

        /**
         * The chain discriminant of an I105 literal: a named sentinel's, or the numeric
         * sentinel under which the literal decodes. A numeric sentinel's digits can run into the
         * payload (`n52…` may be chain 5 with a payload starting with `2`), so such a literal is
         * decoded as Rust decodes it (section 2.4). Returns `null` when there is no such reading.
         */
        @JvmStatic
        fun detectI105Discriminant(input: String): Int? {
            val literal = input.trim()
            namedI105Discriminant(literal)?.let { return it }
            return try {
                AccountIdBytes.fromI105(literal).discriminant
            } catch (_: AccountIdCommitmentException) {
                null
            }
        }

    }
}

// -- Private helpers --

/** Runs a section 2.3 or 2.4 decode, reporting its refusal as an [AccountAddressException]. */
@Throws(AccountAddressException::class)
private inline fun <T> commitmentCall(decode: () -> T): T =
    try {
        decode()
    } catch (error: AccountIdCommitmentException) {
        throw error.toAccountAddressException()
    }

/** The [AccountAddressErrorCode] with this refusal's stable `ERR_*` code. */
internal fun AccountIdCommitmentException.toAccountAddressException(): AccountAddressException {
    val category = AccountAddressErrorCode.entries.firstOrNull { it.code == code }
        ?: AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT
    return AccountAddressException(category, message ?: code).also { it.initCause(this) }
}

private fun requireExactAccountLiteral(input: String) {
    if (input != input.trim()) {
        throw AccountAddressException(AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
            "account address must not contain surrounding whitespace")
    }
}

@Throws(AccountAddressException::class)
private fun ensureCanonicalI105Literal(literal: String, discriminant: Int, address: AccountAddress) {
    val canonical = address.toI105(discriminant)
    if (canonical != literal) {
        throw AccountAddressException(
            AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT,
            "account address literals must use canonical I105 form",
        )
    }
}

/**
 * Admits one controller key before any ID is built from it: the local Ed25519 and ML-DSA shape
 * checks, then Rust's `CurveId::admit_public_key` through the native admission export.
 */
@Throws(AccountAddressException::class)
private fun admitControllerKey(curveId: Int, publicKey: ByteArray) {
    if (publicKey.isEmpty() || publicKey.size > AccountAddressNative.MAX_PUBLIC_KEY_BYTES) {
        throw AccountAddressException(
            AccountAddressErrorCode.INVALID_PUBLIC_KEY,
            "invalid canonical public-key envelope: ${publicKey.size} bytes",
        )
    }
    if (curveId == 0x01 && !Ed25519PublicKeyAdmission.isValid(publicKey)) {
        throw AccountAddressException(
            AccountAddressErrorCode.INVALID_PUBLIC_KEY,
            "invalid Ed25519 public key: expected a canonical point in the prime-order subgroup",
        )
    }
    MlDsaPublicKeyAdmission.rejection(curveId, publicKey)?.let { reason ->
        throw AccountAddressException(AccountAddressErrorCode.INVALID_PUBLIC_KEY, reason)
    }
    AccountAddressNative.validateSingle(curveId, publicKey)
}

// -- Encoding helpers --

@Throws(AccountAddressException::class)
internal fun curveIdForAlgorithm(algorithm: String): Byte {
    val curveId = when (algorithm) {
        "ed25519" -> 1
        "secp256k1" -> 4
        "ml-dsa" -> 2
        "bls_normal" -> 3
        "bls_small" -> 5
        "gost3410-2012-256-paramset-a" -> 10
        "gost3410-2012-256-paramset-b" -> 11
        "gost3410-2012-256-paramset-c" -> 12
        "gost3410-2012-512-paramset-a" -> 13
        "gost3410-2012-512-paramset-b" -> 14
        "sm2" -> 15
        "ml-dsa-87" -> 16
        "aigis-sig2-sm3" -> 17
        else -> throw AccountAddressException(
            AccountAddressErrorCode.UNKNOWN_ALGORITHM,
            "unknown canonical signing algorithm: $algorithm",
        )
    }
    return curveId.toByte()
}

@Throws(AccountAddressException::class)
private fun ensureKnownCurve(curveId: Int, context: String) {
    if (algorithmForCurveId(curveId) == null) {
        throw AccountAddressException(
            AccountAddressErrorCode.UNKNOWN_CURVE,
            "$context: unknown curve id $curveId",
        )
    }
}

/** The I105 literal of [canonical] for chain [prefix] (section 2.4): sentinel, digits, checksum. */
@Throws(AccountAddressException::class)
internal fun encodeI105(prefix: Int, canonical: ByteArray): String {
    val discriminant = normalizeI105Discriminant(prefix, "i105 discriminant")
    val digits = encodeBase105(canonical)
    val checksum = i105ChecksumDigits(canonical)
    return buildString {
        append(i105SentinelForDiscriminant(discriminant))
        for (digit in digits) append(I105_ALPHABET[digit])
        for (digit in checksum) append(I105_ALPHABET[digit])
    }
}

@Throws(AccountAddressException::class)
private fun normalizeI105Discriminant(discriminant: Int, context: String): Int {
    if (discriminant < 0 || discriminant > I105_DISCRIMINANT_MAX) {
        throw AccountAddressException(
            AccountAddressErrorCode.INVALID_I105_PREFIX,
            "$context out of range: $discriminant",
        )
    }
    return discriminant
}

private fun i105SentinelForDiscriminant(discriminant: Int): String = when (discriminant) {
    I105_DISCRIMINANT_SORA -> I105_SENTINEL_SORA
    I105_DISCRIMINANT_TEST -> I105_SENTINEL_TEST
    I105_DISCRIMINANT_DEV -> I105_SENTINEL_DEV
    else -> "$I105_SENTINEL_NUMERIC_PREFIX$discriminant"
}

/** The discriminant of a named sentinel (`sora`, `test`, `dev`) that starts [encoded]. */
private fun namedI105Discriminant(encoded: String): Int? = when {
    encoded.startsWith(I105_SENTINEL_SORA) -> I105_DISCRIMINANT_SORA
    encoded.startsWith(I105_SENTINEL_TEST) -> I105_DISCRIMINANT_TEST
    encoded.startsWith(I105_SENTINEL_DEV) -> I105_DISCRIMINANT_DEV
    else -> null
}

internal fun i105ChecksumDigits(canonical: ByteArray): IntArray = bech32mChecksum(canonical)

private fun convertToBase32(data: ByteArray): IntArray {
    var acc = 0
    var bits = 0
    val out = ArrayList<Int>((data.size * 8 + 4) / 5)
    for (byte in data) {
        acc = (acc shl 8) or (byte.toInt() and 0xFF)
        bits += 8
        while (bits >= 5) {
            bits -= 5
            out.add((acc shr bits) and 0x1F)
        }
    }
    if (bits > 0) {
        out.add((acc shl (5 - bits)) and 0x1F)
    }
    return out.toIntArray()
}

private fun expandHrp(hrp: String): IntArray {
    val out = ArrayList<Int>(hrp.length * 2 + 1)
    for (character in hrp) {
        val code = character.code
        out.add(code shr 5)
    }
    out.add(0)
    for (character in hrp) {
        out.add(character.code and 0x1F)
    }
    return out.toIntArray()
}

private fun bech32Polymod(values: IntArray): Int {
    val generators = intArrayOf(0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3)
    var chk = 1
    for (value in values) {
        val top = chk ushr 25
        chk = ((chk and 0x1ff_ffff) shl 5) xor value
        for (index in generators.indices) {
            if (((top ushr index) and 1) == 1) {
                chk = chk xor generators[index]
            }
        }
    }
    return chk
}

private fun bech32mChecksum(data: ByteArray): IntArray {
    val values = ArrayList<Int>()
    values.addAll(expandHrp("snx").toList())
    values.addAll(convertToBase32(data).toList())
    repeat(I105_CHECKSUM_LEN) {
        values.add(0)
    }
    val polymod = bech32Polymod(values.toIntArray()) xor BECH32M_CONST
    return IntArray(I105_CHECKSUM_LEN) { index ->
        val shift = 5 * (I105_CHECKSUM_LEN - 1 - index)
        (polymod ushr shift) and 0x1F
    }
}

/** Base-105 digits of [input], most significant first, one zero digit per leading zero byte. */
private fun encodeBase105(input: ByteArray): IntArray {
    val base = I105_ALPHABET.size
    if (input.isEmpty()) return intArrayOf(0)
    val value = IntArray(input.size) { input[it].toInt() and 0xFF }
    var leadingZeros = 0
    while (leadingZeros < value.size && value[leadingZeros] == 0) leadingZeros++
    val digits = ArrayList<Int>()
    var start = leadingZeros
    while (start < value.size) {
        var remainder = 0
        for (i in start until value.size) {
            val acc = (remainder shl 8) or value[i]
            value[i] = acc / base
            remainder = acc % base
        }
        digits.add(remainder)
        while (start < value.size && value[start] == 0) start++
    }
    repeat(leadingZeros) { digits.add(0) }
    if (digits.isEmpty()) digits.add(0)
    digits.reverse()
    return digits.toIntArray()
}
