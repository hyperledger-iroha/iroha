package org.hyperledger.iroha.sdk.client

import java.io.File
import java.math.BigInteger
import java.security.MessageDigest
import org.hyperledger.iroha.sdk.core.model.NetworkId
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

/** Metadata checks and certified page verification through the shipping JNI bridge. */
class NativeFinalityCheckpointAdvanceBridgeTest {
    private val network = NetworkId.fromBytes(ByteArray(32) { 0x11 })
    private val checkpoint = byteArrayOf(1, 2, 3)
    private val sha = MessageDigest.getInstance("SHA-256").digest(checkpoint)
    private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it.toInt() and 255) }
    private fun metadata(): Map<String, Any?> = mapOf(
        "schema" to "iroha.fi-checkpoint-advance.verified.v1", "networkId" to network.literal,
        "chainId" to "chain", "anchorHeight" to "9007199254740993", "height" to "9007199254740995",
        "proofCount" to "3", "checkpointSha256" to hex(sha), "contextId" to "33".repeat(32), "blockHash" to "55".repeat(32))
    private fun decode(fields: Map<String, Any?> = metadata(), bytes: ByteArray = checkpoint) =
        VerifiedFiCheckpointAdvance.fromNativeResult(bytes, JsonEncoder.encode(fields).toByteArray(),
            network, "chain", BigInteger("9007199254740993"), 3)

    @Test fun typedAdvanceRetainsExactCheckpointAndLosslessMetadataWithDefensiveCopies() {
        val bytes = checkpoint.copyOf(); val value = decode(bytes = bytes); bytes.fill(0)
        value.checkpointBytes.fill(0); value.contextId.fill(0); value.blockHash.fill(0); value.checkpointSha256.fill(0)
        assertContentEquals(checkpoint, value.checkpointBytes); assertContentEquals(sha, value.checkpointSha256)
        assertEquals(BigInteger("9007199254740995"), value.height)
        assertEquals(BigInteger("9007199254740993"), value.anchorHeight)
        assertEquals(3, value.proofCount); assertEquals(network, value.networkId)
    }

    @Test fun typedAdvanceRejectsSubstitutedCheckpointUnknownFieldsAndMismatchedLocalPins() {
        for (fields in listOf(metadata() + ("unknown" to null), metadata() - "contextId",
            metadata() + ("height" to "9007199254740994"), metadata() + ("proofCount" to 3),
            metadata() + ("chainId" to "other"), metadata() + ("anchorHeight" to "2"),
            metadata() + ("contextId" to "22".repeat(32)), metadata() + ("checkpointSha256" to "AA".repeat(32)))) {
            assertFails { decode(fields) }
        }
        assertFails { decode(bytes = byteArrayOf(4, 5, 6)) }
        assertFails { VerifiedFiCheckpointAdvance.fromNativeResult(checkpoint, ByteArray(4097), network, "chain", BigInteger.TEN, 3) }
    }

    @Test fun inputBoundsSingleFrameAndWrongOriginalDigestFailBeforeNativeCall() {
        fun verify(frames: List<ByteArray> = listOf(byteArrayOf(1), byteArrayOf(2)),
            bytes: ByteArray = checkpoint, digest: ByteArray = sha) =
            NativeFinalityCheckpointAdvanceBridge.advanceFiCheckpointV1(bytes, frames, network, "chain",
                digest, BigInteger.valueOf(2), ByteArray(32) { 0x33 })
        assertFailsWith<IllegalArgumentException> { verify(frames = emptyList()) }
        assertFailsWith<IllegalArgumentException> { verify(frames = listOf(byteArrayOf(1))) }
        assertFailsWith<IllegalArgumentException> { verify(frames = List(4097) { byteArrayOf(1) }) }
        assertFailsWith<IllegalArgumentException> { verify(frames = listOf(ByteArray(16 * 1024 * 1024), byteArrayOf(1))) }
        assertFailsWith<IllegalArgumentException> { verify(frames = listOf(byteArrayOf(), byteArrayOf(1))) }
        assertFailsWith<IllegalArgumentException> { verify(bytes = byteArrayOf()) }
        assertFailsWith<IllegalArgumentException> { verify(digest = ByteArray(32) { 0x55 }) }
    }

    @Test fun realJniRejectsMalformedFramesUnderMatchingRetainedCheckpointDigest() {
        assertTrue(NativeFinalityCheckpointAdvanceBridge.isNativeAvailable(), "Requires qualified checkpoint advance JNI producer")
        assertFailsWith<IllegalArgumentException> {
            NativeFinalityCheckpointAdvanceBridge.advanceFiCheckpointV1(checkpoint,
                listOf(byteArrayOf(1), byteArrayOf(2)), network, "chain", sha,
                BigInteger.valueOf(2), ByteArray(32) { 0x33 })
        }
    }

    // The Rust native_checkpoint_advance_fixtures exporter certifies heights 2 through 4.
    @Test fun certifiedPageAdvancesThroughJniAndRefusesSubstitutions() {
        val root = generateSequence(File(System.getProperty("user.dir"))) { it.parentFile }
            .map { File(it, "fixtures/sumeragi/native-finality") }.first { it.isDirectory }
        fun load(name: String, sha256: String): ByteArray {
            val bytes = File(root, name).readBytes()
            assertEquals(sha256, hex(MessageDigest.getInstance("SHA-256").digest(bytes)), name)
            return bytes
        }
        val original = load("height-2-checkpoint.nrt",
            "78b57a507345678836d943b1252f3f8078c32f55657ab6078b7e4347aabb6a6e")
        val promoted = load("advance/height-4-checkpoint.nrt",
            "23e681cb4bbe4071447549e9777a3c14e887ff60971298859ea515b87989f291")
        val proofs = listOf(
            load("advance/proof-2.nrt",
                "9fafe0cb209c18c102eccf4f8b2c3b0ee42d798cc036aea16450c6f66b13f19b"),
            load("advance/proof-3.nrt",
                "9df3b69a7859b73505c01960a16ca03272b64801efc72eb27b430ad20317ae12"),
            load("advance/proof-4.nrt",
                "3e15b9b30a88dcf0ba16ecb5db431d58040b38baa1196d4fe3e74fe4b1dda1f3"),
        )
        val trustedNetwork = NetworkId.parse("hash:B8133AA4563578943322CA6D368C5D8E088A9957DBE02FDEC5187E04983915F1#115A")
        val trustedChain = "portable-native-fixture"
        val anchorContext = "cbd9e24ba5738317d6ee06c15c1445e696c8e5d9092724d484c35bd03fc80099".hexToByteArray()
        val digest = MessageDigest.getInstance("SHA-256").digest(original)
        fun advance(
            frames: List<ByteArray>, checkpoint: ByteArray = original, network: NetworkId = trustedNetwork,
            chain: String = trustedChain, sha: ByteArray = digest, height: BigInteger = BigInteger.valueOf(2),
            context: ByteArray = anchorContext,
        ) = NativeFinalityCheckpointAdvanceBridge.advanceFiCheckpointV1(
            checkpoint, frames, network, chain, sha, height, context,
        )

        assertTrue(NativeFinalityCheckpointAdvanceBridge.isNativeAvailable(), "Requires checkpoint advance JNI")
        val result = advance(proofs)
        assertContentEquals(promoted, result.checkpointBytes)
        assertContentEquals(MessageDigest.getInstance("SHA-256").digest(promoted), result.checkpointSha256)
        assertEquals(trustedNetwork, result.networkId)
        assertEquals(trustedChain, result.chainId)
        assertEquals(BigInteger.valueOf(2), result.anchorHeight)
        assertEquals(BigInteger.valueOf(4), result.height)
        assertEquals(proofs.size, result.proofCount)
        assertEquals("22e8fb183a38eed24e20d5aa29e9d8ae6fd93da5b9894aac7e95c951fa154a9d", hex(result.contextId))
        assertEquals("3435725c6468a50eef964ce6a88a9c452a33cbe9bb7c685db145d8475a925669", hex(result.blockHash))

        val mutated = proofs.map { it.copyOf() }
        mutated.last()[0] = (mutated.last()[0].toInt() xor 1).toByte()
        assertFails { advance(mutated) }
        val truncated = proofs.toMutableList()
        truncated[truncated.lastIndex] = truncated.last().dropLast(1).toByteArray()
        assertFails { advance(truncated) }
        assertFails { advance(proofs.drop(1)) }
        assertFails { advance(listOf(proofs[0], proofs[2])) }
        val foreign = NetworkId.fromBytes(ByteArray(32) { 0x11 })
        assertTrue(foreign != trustedNetwork, "Foreign network must be a distinct valid SDK identity")
        assertFails { advance(proofs, network = foreign) }
        assertFails { advance(proofs, chain = trustedChain + "-foreign") }
        val wrongDigest = digest.copyOf()
        wrongDigest[0] = (wrongDigest[0].toInt() xor 1).toByte()
        assertFails { advance(proofs, sha = wrongDigest) }
        assertFails { advance(proofs, height = BigInteger.valueOf(3)) }
        val wrongContext = anchorContext.copyOf()
        wrongContext[0] = (wrongContext[0].toInt() xor 1).toByte()
        assertFails { advance(proofs, context = wrongContext) }
        assertFails { advance(emptyList()) }
        assertFails { advance(listOf(proofs.first())) }
        assertFails { advance(proofs, checkpoint = byteArrayOf()) }
        assertFails { advance(proofs, height = BigInteger.ZERO) }
        assertFails { advance(proofs, sha = digest.dropLast(1).toByteArray()) }
        assertFails { advance(proofs, context = anchorContext.dropLast(1).toByteArray()) }
    }
}
