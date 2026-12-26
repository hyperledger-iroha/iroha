package org.hyperledger.iroha.sdk.core.model.instructions

import org.hyperledger.iroha.sdk.core.model.InstructionBox
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

class InstructionTemplateTest {

    private val stubTemplate = object : InstructionTemplate {
        override val kind: InstructionKind = InstructionKind.MINT
        override val arguments: Map<String, String> = mapOf("asset" to "gold")
    }

    @Test
    fun `toInstructionBox returns box wrapping this payload`() {
        val box = stubTemplate.toInstructionBox()
        assertEquals(InstructionKind.MINT, box.kind)
        assertEquals(mapOf("asset" to "gold"), box.arguments)
    }

    @Test
    fun `toInstructionBox matches InstructionBox of`() {
        val box = stubTemplate.toInstructionBox()
        val expected = InstructionBox.of(stubTemplate)
        assertEquals(expected, box)
    }

    @Test
    fun `required arguments reject missing and blank values with the wire key`() {
        val readers = listOf<Pair<String, (Map<String, String>) -> InstructionTemplate>>(
            "account" to RegisterAccountInstruction.Companion::fromArguments,
            "action" to RemoveAssetKeyValueInstruction.Companion::fromArguments,
            "action" to RemoveKeyValueInstruction.Companion::fromArguments,
            "action" to SetAssetKeyValueInstruction.Companion::fromArguments,
            "action" to SetKeyValueInstruction.Companion::fromArguments,
            "action" to UnregisterInstruction.Companion::fromArguments,
            "asset" to BurnAssetInstruction.Companion::fromArguments,
            "asset" to MintAssetInstruction.Companion::fromArguments,
            "asset" to RegisterZkAssetInstruction.Companion::fromArguments,
            "asset" to TransferAssetInstruction.Companion::fromArguments,
            "bytecode" to UpgradeInstruction.Companion::fromArguments,
            "definition" to RegisterAssetDefinitionInstruction.Companion::fromArguments,
            "destination" to GrantPermissionInstruction.Companion::fromArguments,
            "destination" to GrantRoleInstruction.Companion::fromArguments,
            "destination" to GrantRolePermissionInstruction.Companion::fromArguments,
            "destination" to RevokePermissionInstruction.Companion::fromArguments,
            "destination" to RevokeRoleInstruction.Companion::fromArguments,
            "destination" to RevokeRolePermissionInstruction.Companion::fromArguments,
            "digest_hex" to BindManifestAliasInstruction.Companion::fromArguments,
            "domain" to RegisterDomainInstruction.Companion::fromArguments,
            "election_id" to CastZkBallotInstruction.Companion::fromArguments,
            "escrow_id" to AcceptAssetEscrowInstruction.Companion::fromArguments,
            "escrow_id" to CancelAssetEscrowInstruction.Companion::fromArguments,
            "escrow_id" to MarkEscrowPaymentSentInstruction.Companion::fromArguments,
            "escrow_id" to OpenAssetEscrowInstruction.Companion::fromArguments,
            "escrow_id" to OpenEscrowDisputeInstruction.Companion::fromArguments,
            "escrow_id" to ReleaseAssetEscrowInstruction.Companion::fromArguments,
            "escrow_id" to ResolveEscrowDisputeInstruction.Companion::fromArguments,
            "evidence.digest_hex" to RegisterCapacityDisputeInstruction.Companion::fromArguments,
            "level" to LogInstruction.Companion::fromArguments,
            "manifest_json" to PublishSpaceDirectoryManifestInstruction.Companion::fromArguments,
            "merge" to MergeRwasInstruction.Companion::fromArguments,
            "nft" to RegisterNftInstruction.Companion::fromArguments,
            "parameter" to SetParameterInstruction.Companion::fromArguments,
            "peer" to RegisterPeerWithPopInstruction.Companion::fromArguments,
            "provider_id_hex" to RecordCapacityTelemetryInstruction.Companion::fromArguments,
            "referendum_id" to CastPlainBallotInstruction.Companion::fromArguments,
            "role" to RegisterRoleInstruction.Companion::fromArguments,
            "rwa" to ForceTransferRwaInstruction.Companion::fromArguments,
            "rwa" to FreezeRwaInstruction.Companion::fromArguments,
            "rwa" to HoldRwaInstruction.Companion::fromArguments,
            "rwa" to RedeemRwaInstruction.Companion::fromArguments,
            "rwa" to RegisterRwaInstruction.Companion::fromArguments,
            "rwa" to ReleaseRwaInstruction.Companion::fromArguments,
            "rwa" to SetRwaControlsInstruction.Companion::fromArguments,
            "rwa" to UnfreezeRwaInstruction.Companion::fromArguments,
            "schedule.version" to SetPricingScheduleInstruction.Companion::fromArguments,
            "source" to TransferAssetDefinitionInstruction.Companion::fromArguments,
            "source" to TransferDomainInstruction.Companion::fromArguments,
            "source" to TransferNftInstruction.Companion::fromArguments,
            "source" to TransferRwaInstruction.Companion::fromArguments,
            "trigger" to BurnTriggerRepetitionsInstruction.Companion::fromArguments,
            "trigger" to ExecuteTriggerInstruction.Companion::fromArguments,
            "trigger" to MintTriggerRepetitionsInstruction.Companion::fromArguments,
            "trigger" to RegisterPipelineTriggerInstruction.Companion::fromArguments,
            "trigger" to RegisterPrecommitTriggerInstruction.Companion::fromArguments,
            "trigger" to RegisterTimeTriggerInstruction.Companion::fromArguments,
            "uaid" to ExpireSpaceDirectoryManifestInstruction.Companion::fromArguments,
            "uaid" to RevokeSpaceDirectoryManifestInstruction.Companion::fromArguments,
        )
        for ((key, read) in readers) {
            for (value in listOf(null, "", " ", "\t", "\u2003")) {
                val arguments = if (value == null) emptyMap() else mapOf(key to value)
                val error = assertFailsWith<IllegalArgumentException> { read(arguments) }
                assertEquals("Instruction argument '$key' is required", error.message)
            }
        }
    }

    @Test
    fun `nonblank values retain whitespace and constructors name the parameter`() {
        val id = "  lot  "
        assertEquals(id, FreezeRwaInstruction(id).rwaId)
        assertEquals(id, FreezeRwaInstruction.fromArguments(mapOf("rwa" to id)).rwaId)
        val error = assertFailsWith<IllegalArgumentException> { FreezeRwaInstruction(" ") }
        assertEquals("rwaId must not be blank", error.message)
    }

    @Test
    fun `transfer checks required arguments before parsing quantity`() {
        val error = assertFailsWith<IllegalArgumentException> {
            TransferAssetInstruction.fromArguments(mapOf("asset" to "asset", "quantity" to "1.0"))
        }
        assertEquals("Instruction argument 'destination' is required", error.message)
    }
}
