package org.hyperledger.iroha.sdk.kaigi

/** Stable failure class of a Kaigi operation, shared by every SDK. */
enum class KaigiProofErrorCodeV1(@JvmField val value: Int) {
    INVALID_INPUT(-701),
    INVALID_STATEMENT(-702),
    BLINDING_MISMATCH(-703),
    PROOF_REJECTED(-704),
    KEY_MISMATCH(-705),
    UNAVAILABLE(-706),
    INTERNAL(-707);

    internal companion object {
        fun of(value: Int): KaigiProofErrorCodeV1 = values().firstOrNull { it.value == value } ?: INTERNAL
    }
}

/**
 * A refused Kaigi operation. The text never contains a secret.
 *
 * [namedAccountId] is the account that a participation answer named instead of the requested one,
 * and null for every other refusal.
 */
class KaigiProofExceptionV1 @JvmOverloads constructor(
    @JvmField val code: KaigiProofErrorCodeV1,
    message: String,
    @JvmField val namedAccountId: String? = null,
) : IllegalStateException(message) {
    /** Called by the native bridge. */
    internal constructor(code: Int, message: String) : this(KaigiProofErrorCodeV1.of(code), message)
}

internal fun invalidStatement(message: String): KaigiProofExceptionV1 =
    KaigiProofExceptionV1(KaigiProofErrorCodeV1.INVALID_STATEMENT, message)
