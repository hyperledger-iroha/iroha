// Copyright 2026 Hyperledger Iroha Contributors
// SPDX-License-Identifier: Apache-2.0

package org.hyperledger.iroha.sdk.client

import java.io.File
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class AnonymousBallotWalletV1Test {
    private val checkout = generateSequence(File("").canonicalFile) { it.parentFile }
        .first { it.resolve("fixtures/governance/anonymous_ballot_http_v1/wallet.json").isFile }
    private val fixtures = checkout.resolve("fixtures/governance/anonymous_ballot_http_v1")
    private val fields = JsonParser.parse(fixtures.resolve("wallet.json").readText()) as Map<*, *>
    private val network = fields["network"] as String
    private val board = fixtures.resolve("board.nrt").readBytes()
    private val body = fixtures.resolve("body.nrt").readBytes()

    private fun register(seat: File) = AnonymousBallotWalletV1.startRegistration(
        seat, network, fields["account"] as String, body, fields["assignment"] as String,
    )

    private fun inPrivateDirectory(action: (File) -> Unit) {
        // Some test launchers redirect java.io.tmpdir into the build tree.
        val temporary = File(System.getProperty("java.io.tmpdir")).canonicalFile.toPath()
        val base = if (temporary.startsWith(checkout.toPath())) {
            File(System.getProperty("user.home")).canonicalFile.toPath()
        } else {
            temporary
        }
        check(!base.startsWith(checkout.toPath()))
        val root = Files.createTempDirectory(base, "parliament-mobile-").toFile()
        try {
            action(root.resolve("seat"))
        } finally {
            check(root.deleteRecursively())
        }
    }

    @Test
    fun enrollmentPublishesExactlyOnceAndRecoversTheSamePublicDraft() = inPrivateDirectory { seat ->
        val first = register(seat).use {
            val registration = it.finish()
            assertFailsWith<IllegalStateException> { it.finish() }
            assertFalse(it.cancel())
            registration
        }
        val draft = ParliamentApiV1.checkAnonymousDraft(
            ParliamentApiV1.AnonymousDraft.CREDENTIAL, first.instructionJson(), first.expectedFrame(),
        )
        assertTrue(draft.wireId.endsWith(".credential.register.v1"))
        first.instructionJson().fill(0)
        first.expectedFrame().fill(0)
        val retry = register(seat).use { it.finish() }
        assertContentEquals(first.instructionJson(), retry.instructionJson())
        assertContentEquals(first.expectedFrame(), retry.expectedFrame())
    }

    @Test
    fun cancellationSuppressesPublicationAndCloseIsIdempotent() = inPrivateDirectory { seat ->
        register(seat).use {
            assertTrue(it.cancel())
            assertFailsWith<IllegalStateException> { it.finish() }
        }
        register(seat).use {
            it.close()
            assertFalse(it.cancel())
            assertFailsWith<IllegalStateException> { it.finish() }
        }
    }

    @Test
    fun authenticatedDisclosureAndChoiceAreBoundToTheBoard() = inPrivateDirectory { seat ->
        val text = AnonymousBallotWalletV1.disclosure(network, board, board)
        assertTrue(text.contains("running counts are public") && text.contains("Network metadata"))
        assertFailsWith<IllegalStateException> {
            AnonymousBallotWalletV1.disclosure(network, board, board.copyOf(board.size - 1))
        }
        assertFailsWith<IllegalArgumentException> {
            AnonymousBallotWalletV1.disclosure(network, board, ByteArray(AnonymousBallotApiV1.BOARD_MAX_BYTES + 1))
        }
        assertFailsWith<IllegalStateException> {
            AnonymousBallotWalletV1.startBallot(
                seat, network, board, board, AnonymousBallotWalletV1.Choice.AYE, text + "!",
            ).use { it.finish() }
        }
        assertFalse(seat.exists())
    }
}
