package org.hyperledger.iroha.sdk.kaigi

/** A 32-byte Kaigi secret in a buffer that [close] clears. Builders borrow it; the owner closes it. */
abstract class KaigiSecretV1 internal constructor(secret: ByteArray, private val label: String) : AutoCloseable {
    private val bytes: ByteArray
    private var closed = false

    init {
        if (secret.size != BYTE_LENGTH) {
            throw KaigiProofExceptionV1(
                KaigiProofErrorCodeV1.INVALID_INPUT, "$label must contain exactly $BYTE_LENGTH bytes",
            )
        }
        bytes = secret.copyOf()
    }

    /** Return a copy for private storage. The caller clears it after use. */
    fun exportCopy(): ByteArray = borrow { it.copyOf() }

    @Synchronized
    internal fun <T> borrow(action: (ByteArray) -> T): T {
        check(!closed) { "Kaigi $label is closed" }
        return action(bytes)
    }

    /** Clear the secret. Later use fails. */
    @Synchronized
    final override fun close() {
        bytes.fill(0)
        closed = true
    }

    companion object {
        /** Exact width of every Kaigi secret. */
        const val BYTE_LENGTH: Int = 32
    }
}
