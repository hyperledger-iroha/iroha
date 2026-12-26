package org.hyperledger.iroha.sdk.kaigi

import java.io.File
import java.util.Base64
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiAuthorizationScalarV1
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiInstructionUtils
import org.hyperledger.iroha.sdk.core.model.instructions.KaigiWireInstructionV1
import org.hyperledger.iroha.sdk.tx.norito.NoritoJavaCodecAdapter

/** Private Kaigi proving over the fixture that every SDK shares. A missing native export fails. */
class KaigiPrivateCallsV1Test {
    private val fixture = loadFixture()
    private val cases = (fixture["cases"] as List<*>).map { it as Map<*, *> }.associateBy { it["name"] as String }
    private val network = NetworkId.fromBytes(hex(text(fixture, "network_id")))
    private val call = KaigiInstructionUtils.CallId(text(fixture, "domain_id"), text(fixture, "call_name"))
    private val host = text(fixture, "host_id")
    private val durationMs = fixture["duration_ms"] as Long
    private val billedGas = fixture["billed_gas"] as Long

    @Test
    fun `statements outputs and proofs match the shared fixture`() {
        for ((name, case) in cases) {
            val statement = statement(name)
            assertContentEquals(base64(text(case, "statement")), statement.frame(), name)
            blinding(name).use { assertEquals(outputs(case), KaigiProofsV1.derive(statement, it), name) }
            KaigiProofsV1.verify(statement, artifacts(case), keyHash(name))
        }
        val hashes = KaigiProofsV1.verifyingKeyHashes()
        assertContentEquals(keyHash("join"), hashes[0])
        assertContentEquals(keyHash("usage"), hashes[1])
    }

    @Test
    fun `builders return the fixture instruction around a fresh proof`() {
        val output = System.getenv("IROHA_KAIGI_PROOF_OUTPUT_DIR")
        for ((name, case) in cases) {
            val expected = base64(text(case, "instruction"))
            assertContentEquals(expected, encode(assemble(name, artifacts(case))), name)
            val built = blinding(name).use { build(name, it) }
            // The proof is randomized; every other argument is fixed.
            val fixed = assemble(name, artifacts(case))
            assertEquals(fixed.arguments - "proof", built.arguments - "proof", name)
            assertNotEquals(fixed.arguments["proof"], built.arguments["proof"], name)
            val fresh = KaigiProofArtifactsV1(outputs(case), base64(built.arguments.getValue("proof")))
            KaigiProofsV1.verify(statement(name), fresh, keyHash(name))
            if (output != null) File(output, "kotlin-$name.norito").writeBytes(encode(built))
        }
    }

    @Test
    fun `every fixture negative is refused with its code`() {
        val negatives = (fixture["negatives"] as List<*>).map { it as Map<*, *> }
        assertTrue(negatives.size >= 40)
        for (negative in negatives) {
            val name = text(negative, "case")
            val case = cases.getValue(name)
            fun part(key: String, original: ByteArray): ByteArray =
                (negative[key] as String?)?.let { base64(it) } ?: original
            val label = "$name/${negative["name"]}"
            val refused = assertFailsWith<KaigiProofExceptionV1>(label) {
                KaigiProofNativeV1.call {
                    verify(
                        part("statement", base64(text(case, "statement"))),
                        part("outputs", outputs(case).toBytes()) + part("proof", base64(text(case, "proof"))),
                        part("key_hash", keyHash(name)),
                    )
                }
            }
            assertEquals((negative["code"] as Long).toInt(), refused.code.value, "$label: ${refused.message}")
            assertFalse(refused.message.isNullOrEmpty(), label)
        }
    }

    @Test
    fun `blindings are owned redacted and cleared`() {
        val first = KaigiBlindingV1.generate()
        val second = KaigiBlindingV1.generate()
        val copy = first.exportCopy()
        assertEquals(32, copy.size)
        assertFalse(copy.contentEquals(second.exportCopy()))
        assertEquals("KaigiBlindingV1([REDACTED])", first.toString())
        val restored = KaigiBlindingV1(copy)
        copy.fill(0)
        assertContentEquals(first.exportCopy(), restored.exportCopy())
        var owned = ByteArray(0)
        first.borrow { owned = it }
        listOf(first, second, restored).forEach(KaigiBlindingV1::close)
        assertContentEquals(ByteArray(32), owned)
        assertFailsWith<IllegalStateException> { first.exportCopy() }
        assertFailsWith<IllegalStateException> { KaigiProofsV1.prove(statement("create"), first) }
        for (size in listOf(0, 31, 33)) {
            val refused = assertFailsWith<KaigiProofExceptionV1> { KaigiBlindingV1(ByteArray(size)) }
            assertEquals(KaigiProofErrorCodeV1.INVALID_INPUT, refused.code)
        }
    }

    @Test
    fun `native code refuses an unusable blinding`() {
        for (value in listOf(ByteArray(32), ByteArray(32) { -1 })) {
            KaigiBlindingV1(value).use {
                val refused = assertFailsWith<KaigiProofExceptionV1> { KaigiProofsV1.derive(statement("create"), it) }
                assertEquals(KaigiProofErrorCodeV1.INVALID_INPUT, refused.code)
            }
        }
    }

    @Test
    fun `a wrong blinding fails before proving`() {
        KaigiBlindingV1(hex(text(fixture, "wrong_blinding"))).use { wrong ->
            for ((name, stored) in listOf("leave" to "activeCommitment", "end" to "hostCommitment", "usage" to "hostCommitment")) {
                val refused = assertFailsWith<KaigiProofExceptionV1>(name) { build(name, wrong) }
                assertEquals(KaigiProofErrorCodeV1.BLINDING_MISMATCH, refused.code)
                assertTrue(refused.message!!.contains(stored))
            }
        }
    }

    @Test
    fun `state that cannot support the action is refused`() {
        val attempts = listOf(
            { KaigiStatementV1.join(joined()) },
            { KaigiStatementV1.leave(member()) },
            { KaigiStatementV1.hostEnd(joined()) },
            { KaigiStatementV1.usage(joined(), 1, 0) },
            { KaigiStatementV1.hostEnd(member(subject = host, sequence = 0)) },
        )
        for (attempt in attempts) {
            val refused = assertFailsWith<KaigiProofExceptionV1> { attempt() }
            assertEquals(KaigiProofErrorCodeV1.INVALID_STATEMENT, refused.code)
        }
        assertFailsWith<IllegalArgumentException> {
            KaigiCallStateV1(network, call, host, host, 0, ByteArray(32), 0)
        }
    }

    @Test
    fun `participation becomes call state`() {
        assertEquals(joined(), KaigiCallStateV1.fromParticipation(network, participation()))
        val invited = participation("host_account_id" to null, "active_commitment_hex" to null)
        assertEquals(member(), KaigiCallStateV1.fromParticipation(network, invited, host))
        val refusals = listOf(
            { KaigiCallStateV1.fromParticipation(network, invited) },
            { KaigiCallStateV1.fromParticipation(network, participation(), text(fixture, "successor_id")) },
            { KaigiCallStateV1.fromParticipation(network, participation("status" to "\"ended\"")) },
            { KaigiCallStateV1.fromParticipation(network, participation("privacy_mode" to "\"transparent\"")) },
            { KaigiCallStateV1.fromParticipation(network, participation("sequence" to null)) },
            { KaigiCallStateV1.fromParticipation(network, participation("roster_root_hex" to "\"${"AB".repeat(32)}\"")) },
            { KaigiCallStateV1.fromParticipation(network, participation("segments_recorded" to "4294967296")) },
            { KaigiCallStateV1.fromParticipation(network, "[]") },
            { KaigiCallStateV1.fromParticipation(network, "{") },
        )
        for (refusal in refusals) {
            val refused = assertFailsWith<KaigiProofExceptionV1> { refusal() }
            assertEquals(KaigiProofErrorCodeV1.INVALID_STATEMENT, refused.code)
        }
    }

    @Test
    fun `stale rejections are a retry signal`() {
        val root = text(fixture, "stale_roster_root_error")
        val usage = text(fixture, "stale_usage_context_error")
        assertEquals(KaigiStaleStateV1.ROSTER_ROOT, KaigiStaleStateV1.fromRejection("Invalid: $root."))
        assertEquals(
            KaigiStaleStateV1.USAGE_CONTEXT,
            KaigiStaleStateV1.fromRejection(RuntimeException("submission failed", IllegalStateException(usage))),
        )
        assertNull(KaigiStaleStateV1.fromRejection("proof verification failed"))
    }

    private fun statement(name: String): KaigiStatementV1 = when (name) {
        "create" -> KaigiStatementV1.hostCreate(network, call, host)
        "join" -> KaigiStatementV1.join(member())
        "leave" -> KaigiStatementV1.leave(joined())
        "end" -> KaigiStatementV1.hostEnd(hosting())
        else -> KaigiStatementV1.usage(hosting(), durationMs, billedGas)
    }

    private fun build(name: String, blinding: KaigiBlindingV1): KaigiWireInstructionV1 = when (name) {
        "create" -> KaigiPrivateCallsV1.create(network, call, host, blinding)
        "join" -> KaigiPrivateCallsV1.join(member(), blinding)
        "leave" -> KaigiPrivateCallsV1.leave(joined(), blinding, text(fixture, "successor_id"))
        "end" -> KaigiPrivateCallsV1.end(hosting(), blinding, fixture["ended_at_ms"] as Long)
        else -> KaigiPrivateCallsV1.recordUsage(hosting(), blinding, durationMs, billedGas)
    }

    private fun assemble(name: String, artifacts: KaigiProofArtifactsV1): KaigiWireInstructionV1 = when (name) {
        "create" -> KaigiPrivateCallsV1.create(artifacts, call, host)
        "join" -> KaigiPrivateCallsV1.join(artifacts, member(), text(fixture, "participant_id"))
        "leave" -> KaigiPrivateCallsV1.leave(artifacts, joined(), text(fixture, "successor_id"))
        "end" -> KaigiPrivateCallsV1.end(artifacts, hosting(), fixture["ended_at_ms"] as Long)
        else -> KaigiPrivateCallsV1.recordUsage(artifacts, hosting(), durationMs, billedGas)
    }

    private fun member(
        subject: String = text(fixture, "participant_id"),
        sequence: Long = fixture["participation_sequence"] as Long,
        commitment: String? = null,
    ) = KaigiCallStateV1(
        network, call, host, subject, sequence,
        hex(text(cases.getValue("end"), "pre_roster_root")),
        (fixture["segment_index"] as Long).toInt(),
        commitment?.let { KaigiAuthorizationScalarV1.fromLeBytes(hex(it)) },
    )

    private fun joined() = member(commitment = text(cases.getValue("join"), "commitment"))
    private fun hosting() = member(host, 0, text(cases.getValue("create"), "commitment"))

    private fun participation(vararg changes: Pair<String, String?>): String {
        val fields = linkedMapOf<String, String?>(
            "call_id" to "\"${call.domainId}:${call.callName}\"",
            "privacy_mode" to "\"private\"",
            "status" to "\"active\"",
            "expires_at_ms" to "1",
            "is_host" to "false",
            "active" to "true",
            "admission_granted" to "false",
            "original_account_id" to "\"${text(fixture, "participant_id")}\"",
            "host_account_id" to "\"$host\"",
            "sequence" to "${fixture["participation_sequence"]}",
            "active_commitment_hex" to "\"${text(cases.getValue("join"), "commitment")}\"",
            "roster_root_hex" to "\"${text(cases.getValue("end"), "pre_roster_root")}\"",
            "segments_recorded" to "${fixture["segment_index"]}",
        )
        fields.putAll(changes)
        return fields.filterValues { it != null }.map { "\"${it.key}\":${it.value}" }.joinToString(",", "{", "}")
    }

    private fun blinding(name: String) = KaigiBlindingV1(
        hex(text(fixture, if (name == "join" || name == "leave") "participant_blinding" else "host_blinding")),
    )

    private fun keyHash(name: String): ByteArray =
        hex(text(fixture, if (name == "usage") "usage_key_hash" else "authorization_key_hash"))

    private fun outputs(case: Map<*, *>) = KaigiProofOutputsV1(
        KaigiAuthorizationScalarV1.fromLeBytes(hex(text(case, "commitment"))),
        KaigiAuthorizationScalarV1.fromLeBytes(hex(text(case, "nullifier"))),
        hex(text(case, "pre_roster_root")),
    )

    private fun artifacts(case: Map<*, *>) = KaigiProofArtifactsV1(outputs(case), base64(text(case, "proof")))

    private fun encode(instruction: KaigiWireInstructionV1): ByteArray =
        NoritoJavaCodecAdapter.encodeInstructionBox(instruction.toInstructionBox())

    private fun text(holder: Map<*, *>, key: String): String = requireNotNull(holder[key]) { key } as String
    private fun base64(value: String): ByteArray = Base64.getDecoder().decode(value)
    private fun hex(value: String): ByteArray =
        ByteArray(value.length / 2) { value.substring(it * 2, it * 2 + 2).toInt(16).toByte() }

    private fun loadFixture(): Map<*, *> {
        var directory: File? = File(".").canonicalFile
        while (directory != null && !File(directory, FIXTURE).isFile) directory = directory.parentFile
        return JsonParser.parse(File(requireNotNull(directory) { FIXTURE }, FIXTURE).readText()) as Map<*, *>
    }

    private companion object {
        const val FIXTURE = "fixtures/kaigi/private_proofs_v1.json"
    }
}
