package org.hyperledger.iroha.sdk.connect

/** Raised for invalid or oversized Connect journal records, corruption, or storage failures. */
class ConnectJournalException : Exception {
    constructor(message: String) : super(message)
    constructor(message: String, cause: Throwable) : super(message, cause)

    companion object {
        private const val serialVersionUID = 1L
    }
}
