@file:OptIn(kotlin.io.encoding.ExperimentalEncodingApi::class)

package org.hyperledger.iroha.sdk.core.model.instructions

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class ReplicationOrderInstructionsTest {
    private val orderId = "44".repeat(32)
    private val archiveId = "45".repeat(32)
    private val providerId = "11".repeat(32)
    private val providerOwner =
        "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"
    private val policyId = "21".repeat(32)
    private val predecessorDigest = "32".repeat(32)
    private val policyDigest = "43".repeat(32)
    private val blockHash = "54".repeat(32)

    private fun authority(
        revision: Long = 2,
        predecessor: String? = predecessorDigest,
        owner: String = providerOwner,
        signer: String = providerOwner,
    ) = ProviderIngestCompletionAuthorityV1(
        providerOwner = owner,
        completionSigner = signer,
        signerPolicy = ProviderIngestCompletionSignerPolicyV1(
            policyId = policyId,
            revision = revision,
            predecessorDigest = predecessor,
            policyDigest = policyDigest,
        ),
    )

    private fun anchor(height: Long = 41) =
        ProviderIngestFinalizedAnchorV1(height, blockHash)

    @Test
    fun `issue arguments are canonical and roundtrip`() {
        val instruction = IssueReplicationOrderInstruction(orderId, "AQID", 20, 28)
        assertEquals("IssueReplicationOrder", instruction.arguments["action"])
        assertEquals(null, instruction.arguments["musubi_archive_id_hex"])
        assertEquals(instruction, IssueReplicationOrderInstruction.fromArguments(instruction.arguments))

        val bound = IssueReplicationOrderInstruction(orderId, "AQID", 20, 28, archiveId)
        assertEquals(archiveId, bound.arguments["musubi_archive_id_hex"])
        assertEquals(bound, IssueReplicationOrderInstruction.fromArguments(bound.arguments))
    }

    @Test
    fun `issue rejects malformed identifiers payloads and windows`() {
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction("AA".repeat(32), "AQID", 20, 28)
        }
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction("00".repeat(32), "AQID", 20, 28)
        }
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction(orderId, "AQID\n", 20, 28)
        }
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction(orderId, "AQID", 20, 20)
        }
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction(orderId, "AQID", 29, 28)
        }
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction(orderId, "AQID", 20, 28, "00".repeat(32))
        }
    }

    @Test
    fun `raw order id conversion is fixed width and bounded`() {
        val bytes = ByteArray(32) { 0x80.toByte() }
        val instruction = IssueReplicationOrderInstruction.fromOrderBytes(bytes, byteArrayOf(1), 1, 2)
        assertEquals("80".repeat(32), instruction.orderIdHex)
        val bound = IssueReplicationOrderInstruction.fromOrderBytes(
            bytes,
            byteArrayOf(1),
            1,
            2,
            ByteArray(32) { 0x7f },
        )
        assertEquals("7f".repeat(32), bound.musubiArchiveIdHex)
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction.fromOrderBytes(ByteArray(31) { 1 }, byteArrayOf(1), 1, 2)
        }
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction.fromOrderBytes(ByteArray(32), byteArrayOf(1), 1, 2)
        }
    }

    @Test
    fun `issue rejects oversized decoded payload`() {
        val oversized = kotlin.io.encoding.Base64.encode(ByteArray(1024 * 1024 + 1) { 1 })
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction(orderId, oversized, 1, 2)
        }
    }

    @Test
    fun `argument decoders reject confused deputy fields`() {
        val issue = IssueReplicationOrderInstruction(orderId, "AQID", 20, 28)
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction.fromArguments(issue.arguments + ("unexpected" to "field"))
        }
        assertFailsWith<IllegalArgumentException> {
            IssueReplicationOrderInstruction.fromArguments(
                issue.arguments + ("action" to "CompleteReplicationOrder"),
            )
        }
    }

    @Test
    fun `complete and expire roundtrip and reject malformed epochs`() {
        val complete = CompleteReplicationOrderInstruction(
            orderId,
            providerId,
            28,
            authority(),
            3,
            anchor(),
        )
        assertEquals(
            setOf(
                "action",
                "order_id",
                "provider_id",
                "completion_epoch",
                "expected_authority",
                "expected_assignment_revision",
                "finalized_anchor",
            ),
            complete.arguments.keys,
        )
        assertEquals(complete, CompleteReplicationOrderInstruction.fromArguments(complete.arguments))
        val expire = ExpireReplicationOrderInstruction(orderId, 29)
        assertEquals("ExpireReplicationOrder", expire.arguments["action"])
        assertEquals(expire, ExpireReplicationOrderInstruction.fromArguments(expire.arguments))

        assertFailsWith<IllegalArgumentException> {
            CompleteReplicationOrderInstruction(
                orderId,
                providerId,
                -1,
                authority(),
                3,
                anchor(),
            )
        }
        assertFailsWith<IllegalArgumentException> {
            CompleteReplicationOrderInstruction(
                orderId,
                "00".repeat(32),
                28,
                authority(),
                3,
                anchor(),
            )
        }
        assertFailsWith<IllegalArgumentException> {
            CompleteReplicationOrderInstruction(
                orderId,
                providerId,
                28,
                authority(),
                0,
                anchor(),
            )
        }
        assertFailsWith<IllegalArgumentException> {
            authority(revision = 2, predecessor = null)
        }
        assertFailsWith<IllegalArgumentException> {
            authority(revision = 1, predecessor = predecessorDigest)
        }
        assertFailsWith<IllegalArgumentException> {
            authority(owner = " $providerOwner")
        }
        assertFailsWith<IllegalArgumentException> {
            anchor(height = 0)
        }
        assertFailsWith<IllegalArgumentException> {
            CompleteReplicationOrderInstruction.fromArguments(
                mapOf(
                    "action" to "CompleteReplicationOrder",
                    "order_id" to orderId,
                    "provider_id" to providerId,
                    "completion_epoch" to "28",
                ),
            )
        }
        assertFailsWith<IllegalArgumentException> {
            ExpireReplicationOrderInstruction(orderId, -1)
        }
        assertFailsWith<IllegalArgumentException> {
            ExpireReplicationOrderInstruction.fromArguments(expire.arguments + ("extra" to "x"))
        }
    }
}
