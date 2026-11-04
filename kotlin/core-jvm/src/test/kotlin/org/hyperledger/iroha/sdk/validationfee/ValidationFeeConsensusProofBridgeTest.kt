package org.hyperledger.iroha.sdk.validationfee

import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertArrayEquals
import org.junit.jupiter.api.Test

class ValidationFeeConsensusProofBridgeTest {
    @Test
    fun `hash validation requires the canonical Iroha marker`() {
        ValidationFeeConsensusProofBridge.requireIrohaHash(
            ByteArray(32) { 3 },
            "markedHash",
        )
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.requireIrohaHash(
                ByteArray(32),
                "zeroHash",
            )
        }
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.requireIrohaHash(
                ByteArray(32) { 2 },
                "unmarkedHash",
            )
        }
    }

    @Test
    fun `request rejects invalid checkpoint before loading native code`() {
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.encodeCurrentPolicyProofRequestV2(
                byteArrayOf(),
            )
        }
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.encodeCurrentPolicyProofRequestV2(
                ByteArray(32) { 1 },
            )
        }
    }

    @Test
    fun `verifier rejects malformed immutable binding before loading native code`() {
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.verifyCurrentPolicyProofV2(
                proofNorito = byteArrayOf(1),
                networkId = NetworkId.fromBytes(ByteArray(32) { 1 }),
                policyChainGenesisHash = ByteArray(31) { 1 },
                trustedCheckpoint = byteArrayOf(0x4e, 0x52, 0x54, 0x30),
            )
        }
    }

    @Test
    fun `verified page retains whole JSON and checkpoint without exposing mutable storage`() {
        // Structural owner test only; actual proof authority is granted by the native verifier.
        val source = byteArrayOf(0x4e, 0x52, 0x54, 0x30, 1)
        val original = source.copyOf()
        val json = """{"metadata":{"has_more":true},"projection":null}"""
        val jsonBytes = json.toByteArray(Charsets.UTF_8)
        val page = ValidationFeeConsensusProofBridge.VerifiedPolicyPage(jsonBytes, source)
        jsonBytes.fill(0)
        source[4] = 2
        val returned = page.promotedCheckpoint()
        returned[4] = 3
        assertEquals(json, page.pageJson)
        assertArrayEquals(original, page.promotedCheckpoint())
        val equivalent = ValidationFeeConsensusProofBridge.VerifiedPolicyPage(
            json.toByteArray(Charsets.UTF_8), original,
        )
        assertEquals(equivalent, page)
        assertEquals(equivalent.hashCode(), page.hashCode())
    }

    @Test
    fun `verified page rejects empty JSON and malformed checkpoint`() {
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.VerifiedPolicyPage(byteArrayOf(), checkpoint())
        }
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.VerifiedPolicyPage(
                "{}".toByteArray(Charsets.UTF_8), ByteArray(32) { 1 },
            )
        }
    }

    @Test
    fun `verified page refuses malformed UTF8 rather than replacing bytes`() {
        val malformed = listOf(
            byteArrayOf(0xc0.toByte(), 0xaf.toByte()), // Overlong encoding.
            byteArrayOf(0x80.toByte()), // Isolated continuation.
            byteArrayOf(0xe2.toByte(), 0x82.toByte()), // Truncated character.
            byteArrayOf(0xed.toByte(), 0xa0.toByte(), 0x80.toByte()), // Surrogate.
            byteArrayOf(0xf4.toByte(), 0x90.toByte(), 0x80.toByte(), 0x80.toByte()), // Beyond Unicode.
        )
        for (bytes in malformed) {
            assertThrows(IllegalArgumentException::class.java) {
                ValidationFeeConsensusProofBridge.VerifiedPolicyPage(bytes, checkpoint())
            }
            assertThrows(IllegalArgumentException::class.java) {
                ValidationFeeConsensusProofBridge.VerifiedPolicyPage(
                    "{\"value\":\"".toByteArray(Charsets.UTF_8) + bytes +
                        "\"}".toByteArray(Charsets.UTF_8),
                    checkpoint(),
                )
            }
        }
    }

    @Test
    fun `verified page preserves valid multibyte characters and explicit replacement character`() {
        val json = """{"projection":{"label":"日本語 🏦 �"}}"""
        val page = ValidationFeeConsensusProofBridge.VerifiedPolicyPage(
            json.toByteArray(Charsets.UTF_8), checkpoint(),
        )
        assertEquals(json, page.pageJson)
    }

    @Test
    fun `JSON output has its own inclusive four MiB byte limit`() {
        val bytes = ByteArray(4 * 1024 * 1024) { ' '.code.toByte() }
        bytes[0] = '{'.code.toByte()
        bytes[bytes.lastIndex] = '}'.code.toByte()
        val page = ValidationFeeConsensusProofBridge.VerifiedPolicyPage(bytes, checkpoint())
        assertEquals(bytes.size, page.pageJson.toByteArray(Charsets.UTF_8).size)
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.VerifiedPolicyPage(bytes + ' '.code.toByte(), checkpoint())
        }
    }

    @Test
    fun `JSON output bound counts UTF8 bytes instead of characters`() {
        val json = "\"" + "é".repeat((4 * 1024 * 1024 - 2) / 2) + "\""
        val bytes = json.toByteArray(Charsets.UTF_8)
        assertEquals(4 * 1024 * 1024, bytes.size)
        val page = ValidationFeeConsensusProofBridge.VerifiedPolicyPage(bytes, checkpoint())
        assertEquals(json, page.pageJson)
        assertThrows(IllegalArgumentException::class.java) {
            ValidationFeeConsensusProofBridge.VerifiedPolicyPage(
                (json + " ").toByteArray(Charsets.UTF_8), checkpoint(),
            )
        }
    }

    @Test
    fun `binary proof retains its separate four MiB limit before loading native code`() {
        for (proof in listOf(byteArrayOf(), ByteArray(4 * 1024 * 1024 + 1))) {
            assertThrows(IllegalArgumentException::class.java) {
                ValidationFeeConsensusProofBridge.verifyCurrentPolicyProofV2(
                    proofNorito = proof,
                    networkId = NetworkId.fromBytes(ByteArray(32) { 1 }),
                    policyChainGenesisHash = ByteArray(32) { 1 },
                    trustedCheckpoint = checkpoint(),
                )
            }
        }
    }

    private fun checkpoint(): ByteArray = byteArrayOf(0x4e, 0x52, 0x54, 0x30, 1)
}
