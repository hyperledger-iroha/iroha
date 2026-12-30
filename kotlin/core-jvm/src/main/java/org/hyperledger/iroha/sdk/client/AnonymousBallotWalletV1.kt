// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.client

import java.io.File
import org.hyperledger.iroha.sdk.privacy.PrivacyNativeBridge

/** The two trusted public inputs for [HttpClientTransport.draftAnonymousParliamentInstructionV1]. */
class AnonymousBallotRegistrationV1 internal constructor(json: ByteArray, frame: ByteArray) {
    private val instruction = json.copyOf()
    private val expected = frame.copyOf()

    /** Only this public instruction goes to the authenticated credential draft route. */
    fun instructionJson(): ByteArray = instruction.copyOf()

    /** Compare the complete signed-draft response against this local Norito frame. */
    fun expectedFrame(): ByteArray = expected.copyOf()
}

/**
 * One native preparation. Use with `use` or try-with-resources. [finish] and [close]
 * may block. Run them off the UI thread. Another thread may request cancellation.
 */
class AnonymousBallotJobV1<T> internal constructor(
    private val handle: Long,
    private val decode: (ByteArray) -> T,
) : AutoCloseable {
    init {
        check(handle > 0) { "Native Parliament preparation refused" }
    }

    /** Consume this result once. A cancelled, closed or failed job releases no result. */
    fun finish(): T = decode(checkNotNull(AnonymousBallotWalletNative.finish(handle)) {
        "Parliament preparation failed, was cancelled or has already been consumed"
    })

    /** True when native publication was suppressed. This does not signal worker completion. */
    fun cancel(): Boolean = AnonymousBallotWalletNative.cancel(handle)

    /** Discard this job. If another thread is finishing, also join that call before removing files. */
    override fun close() = AnonymousBallotWalletNative.close(handle)
}

/**
 * Local candidate wallet. Use a new private, backup-excluded directory for each enrollment.
 * Credential generation, choice locking, proving and stamp mining stay in Rust. This API never
 * submits a request. Authenticate the network, invitation and seal independently before use.
 * The testing profile grants no production voting authority.
 */
object AnonymousBallotWalletV1 {
    /** Public choices of the anonymous ballot family. */
    enum class Choice { AYE, NAY, ABSTAIN }

    private fun requireNative() {
        val available = try {
            PrivacyNativeBridge.isNativeAvailable() && AnonymousBallotWalletNative.revision() == 1
        } catch (_: LinkageError) {
            false
        }
        check(available) { "Current native Parliament wallet is unavailable" }
    }

    private fun String.bytes(limit: Int): ByteArray {
        require(length in 1..limit) { "Invalid Parliament wallet text length" }
        return encodeToByteArray(throwOnInvalidSequence = true).also {
            require(it.size <= limit) { "Parliament wallet text exceeds its byte bound" }
        }
    }

    private fun File.directoryBytes(): ByteArray {
        require(isAbsolute) { "Use an absolute path to private native wallet storage" }
        return path.bytes(4096)
    }

    private fun ByteArray.record(maximum: Int = AnonymousBallotApiV1.BOARD_MAX_BYTES): ByteArray {
        require(size in 1..maximum) { "Invalid Parliament record length" }
        return copyOf()
    }

    /**
     * Start enrollment or recover its exact draft. Supply the canonical body context, I105 account
     * and lowercase hexadecimal seat assignment. Sign only after verifying the returned draft.
     */
    @JvmStatic
    fun startRegistration(
        directory: File, network: String, account: String, body: ByteArray, assignmentHex: String,
    ): AnonymousBallotJobV1<AnonymousBallotRegistrationV1> {
        requireNative()
        val id = AnonymousBallotWalletNative.register(
            directory.directoryBytes(), network.bytes(128), account.bytes(4096),
            body.record(163_840), assignmentHex.bytes(64),
        )
        return AnonymousBallotJobV1(id) { json ->
            val frame = checkNotNull(AnonymousBallotWalletNative.registrationFrame(json)) {
                "Invalid native registration frame"
            }
            ParliamentApiV1.checkAnonymousDraft(ParliamentApiV1.AnonymousDraft.CREDENTIAL, json, frame)
            AnonymousBallotRegistrationV1(json, frame)
        }
    }

    /** Show this complete disclosure before asking for a choice and explicit acknowledgement. */
    @JvmStatic
    fun disclosure(network: String, authenticatedSeal: ByteArray, currentBoard: ByteArray): String {
        requireNative()
        return checkNotNull(AnonymousBallotWalletNative.disclosure(
            network.bytes(128), authenticatedSeal.record(), currentBoard.record(),
        )) { "Parliament disclosure refused" }.decodeToString(throwOnInvalidSequence = true)
    }

    /**
     * Supply the exact voter-acknowledged disclosure text. The native directory retains the
     * durable choice even after cancellation. The result is the canonical envelope for
     * [AnonymousBallotToriiClientV1.submitAnonymousBallot]. Direct HTTP exposes network metadata.
     */
    @JvmStatic
    fun startBallot(
        directory: File, network: String, authenticatedSeal: ByteArray, currentBoard: ByteArray,
        choice: Choice, acknowledgedDisclosure: String,
    ): AnonymousBallotJobV1<ByteArray> {
        requireNative()
        val id = AnonymousBallotWalletNative.vote(
            directory.directoryBytes(), network.bytes(128), authenticatedSeal.record(),
            currentBoard.record(), choice.name.lowercase().bytes(7), acknowledgedDisclosure.bytes(4096),
        )
        return AnonymousBallotJobV1(id) { bytes ->
            AnonymousBallotApiV1.requireEnvelope(bytes)
            bytes.copyOf()
        }
    }
}

/** Only opaque job identifiers, public instruction inputs and explicit voter controls cross JNI. */
internal object AnonymousBallotWalletNative {
    @JvmStatic external fun revision(): Int
    @JvmStatic external fun register(
        directory: ByteArray, network: ByteArray, account: ByteArray, body: ByteArray, assignment: ByteArray,
    ): Long
    @JvmStatic external fun registrationFrame(json: ByteArray): ByteArray?
    @JvmStatic external fun disclosure(network: ByteArray, seal: ByteArray, board: ByteArray): ByteArray?
    @JvmStatic external fun vote(
        directory: ByteArray, network: ByteArray, seal: ByteArray, board: ByteArray, choice: ByteArray, ack: ByteArray,
    ): Long
    @JvmStatic external fun finish(id: Long): ByteArray?
    @JvmStatic external fun cancel(id: Long): Boolean
    @JvmStatic external fun close(id: Long)
}
