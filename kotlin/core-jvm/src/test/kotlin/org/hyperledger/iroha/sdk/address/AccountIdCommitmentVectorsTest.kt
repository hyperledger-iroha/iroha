package org.hyperledger.iroha.sdk.address

import java.io.File
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.crypto.Blake2b

/**
 * Checks the account ID commitment against the normative vectors of
 * `specs/account_id_commitment.md` section 10 (`fixtures/account/id_commitment_vectors.json`).
 * Pure JVM: no native bridge is loaded.
 */
class AccountIdCommitmentVectorsTest {
    private val fixture: Map<*, *> = loadFixture()
    private val positives: List<Map<*, *>> = list(fixture["positive"])
    private val negatives: List<Map<*, *>> = list(fixture["negative"])
    private val discriminants: Map<*, *> = map(map(fixture["layout"])["chain_discriminants"])

    @Test
    fun `commitment parameters match the fixture`() {
        val commitment = map(fixture["commitment"])
        assertEquals("blake2b", commitment["function"])
        assertEquals(AccountIdCommitment.DIGEST_LENGTH.toLong(), commitment["digest_len"])
        assertEquals(0L, commitment["key_len"])
        assertEquals("iroha:acct:id:v1", commitment["personalization_ascii"])
        assertContentEquals(hex(commitment["personalization_hex"]), AccountIdCommitment.PERSONALIZATION)
        assertContentEquals(ByteArray(16), hex(commitment["salt_hex"]))
        for (check in list<Map<*, *>>(commitment["check_values"])) {
            val length = (check["digest_len"] as Long).toInt()
            val input = hex(check["input_hex"])
            val expected = hex(check["digest_hex"])
            assertContentEquals(expected, Blake2b.digest(input, length, AccountIdCommitment.PERSONALIZATION))
            if (length == AccountIdCommitment.DIGEST_LENGTH) {
                assertContentEquals(expected, AccountIdCommitment.digest(input))
            }
        }
        val layout = map(fixture["layout"])
        assertEquals(AccountIdCommitment.ID_LENGTH.toLong(), layout["id_len"])
        val headers = map(layout["headers"])
        assertEquals(AccountIdClass.SINGLE_KEY.header.toLong(), headers["single"])
        assertEquals(AccountIdClass.MULTISIG.header.toLong(), headers["multisig"])
        assertEquals(AccountIdClass.PROTOCOL.header.toLong(), headers["protocol"])
    }

    @Test
    fun `curve identifiers follow the section 3_2 table and never the wire tag`() {
        val algorithms = list<Map<*, *>>(fixture["algorithms"])
        assertEquals(13, algorithms.size)
        for (entry in algorithms) {
            val name = entry["algorithm"] as String
            val curve = (entry["curve_id"] as Long).toInt()
            assertEquals(curve, AccountIdCommitment.curveIdOf(name), name)
            assertEquals(name, AccountIdCommitment.algorithmOfCurveId(curve))
            assertNotEquals((entry["public_key_wire_tag"] as Long).toInt(), curve, name)
        }
        assertNull(AccountIdCommitment.algorithmOfCurveId(0))
        assertNull(AccountIdCommitment.algorithmOfCurveId(6))
        assertFailsWith<IllegalArgumentException> { AccountIdCommitment.curveIdOf("Ed25519") }
    }

    @Test
    fun `every positive vector reproduces its preimage, ID and literals`() {
        assertEquals(10, positives.size)
        for (case in positives) {
            val caseId = case["case_id"] as String
            val preimage = preimageOf(case)
            assertContentEquals(hex(case["preimage_hex"]), preimage, caseId)
            assertEquals(case["preimage_len"], preimage.size.toLong(), caseId)
            assertContentEquals(hex(case["preimage_blake2b256_hex"]), Blake2b.digest256(preimage), caseId)

            val expected = hex(case["id_hex"])
            val id = idOf(case)
            assertContentEquals(expected, id.bytes, caseId)
            assertContentEquals(expected.copyOfRange(2, 50), AccountIdCommitment.digest(preimage), caseId)
            assertContentEquals(expected.copyOfRange(2, 50), id.digest(), caseId)
            assertEquals(case["canonical_hex"], id.canonicalHex(), caseId)
            assertEquals(id, AccountIdBytes.parse(expected), caseId)
            assertEquals(id, AccountIdBytes.fromCanonicalHex(case["canonical_hex"] as String), caseId)
            assertEquals(case["class"], className(id.accountClass), caseId)
            val controller = case["controller"] as Map<*, *>?
            if (id.accountClass == AccountIdClass.SINGLE_KEY) {
                val curve = (controller!!["curve_id"] as Long).toInt()
                assertEquals(curve, id.curveId, caseId)
                assertEquals(controller["algorithm"], id.singleKeyAlgorithm(), caseId)
            } else {
                assertNull(id.curveId, caseId)
                assertNull(id.singleKeyAlgorithm(), caseId)
            }

            val literals = map(case["i105"])
            assertEquals(setOf("sora", "test"), literals.keys)
            for ((sentinel, literal) in literals) {
                literal as String
                val discriminant = (discriminants[sentinel] as Long).toInt()
                assertEquals(literal, id.toI105(discriminant), "$caseId $sentinel")
                assertEquals(id, AccountIdBytes.fromI105(literal, discriminant), "$caseId $sentinel")
                assertEquals(id, AccountIdBytes.fromI105(literal, null), "$caseId $sentinel")
                assertEquals(case["i105_chars"], literal.codePointCount(0, literal.length).toLong(), caseId)
                assertEquals(case["i105_utf8_bytes"], literal.toByteArray(Charsets.UTF_8).size.toLong(), caseId)
            }
        }
    }

    @Test
    fun `multisig members are hashed only in canonical order`() {
        val v8 = positives.single { it["case_id"] == "V8" }
        val canonical = membersOf(map(v8["controller"]))
        val threshold = (map(v8["controller"])["threshold"] as Long).toInt()
        assertEquals(canonical, AccountIdCommitment.canonicalMembers(canonical.reversed()))
        val forbidden = negatives.single { it["case_id"] == "N15" }
        val order = list<String>(map(forbidden["witness"])["member_order"])
        val wireTagOrder = order.map { name -> canonical.single { it.algorithm == name } }
        assertFailsWith<IllegalArgumentException> { AccountIdBytes.multisig(1, threshold, wireTagOrder) }
        assertFailsWith<IllegalArgumentException> {
            AccountIdCommitment.multisigPreimage(1, threshold, canonical + canonical.last())
        }
        assertNotEquals(
            AccountIdBytes.parse(hex(forbidden["forbidden_id_hex"])),
            AccountIdBytes.multisig(1, threshold, canonical),
        )
    }

    @Test
    fun `every negative vector of the parser, text and hex layers fails with its code`() {
        assertEquals(22, negatives.size)
        val checked = mutableSetOf<String>()
        for (case in negatives) {
            val caseId = case["case_id"] as String
            when (case["layer"]) {
                "id_bytes" -> {
                    val input = hex(case["input_hex"])
                    if (case["outcome"] == "parses") {
                        val parsed = AccountIdBytes.parse(input)
                        val expected = map(case["parsed"])
                        assertEquals(expected["class"], className(parsed.accountClass), caseId)
                        assertEquals((expected["curve_id"] as Long).toInt(), parsed.curveId, caseId)
                        assertWitnessDoesNotBind(case["admission"] as Map<*, *>?, parsed)
                    } else {
                        assertCode(case) { AccountIdBytes.parse(input) }
                    }
                    checked.add(caseId)
                }
                "i105" -> {
                    val discriminant = (case["chain_discriminant"] as Long).toInt()
                    assertCode(case) { AccountIdBytes.fromI105(case["input"] as String, discriminant) }
                    checked.add(caseId)
                }
                "hex" -> {
                    assertCode(case) { AccountIdBytes.fromCanonicalHex(case["input"] as String) }
                    checked.add(caseId)
                }
                "admission" -> {
                    // Admission steps (W1 to W4) belong to the node. The SDK's share is that the
                    // ID it computes from a mismatching witness never equals the authority.
                    if (case["expected_error"] == "AuthorityWitnessMismatch") {
                        assertWitnessDoesNotBind(case, AccountIdBytes.parse(authorityBytes(case)))
                    }
                }
                else -> error("unknown layer in $caseId")
            }
        }
        assertEquals(
            setOf("N1", "N2a", "N2b", "N3", "N4", "N5", "N6", "N7", "N8", "N9", "N10", "N11", "N12", "N13", "N14", "N21"),
            checked,
        )
    }

    @Test
    fun `parser and hex decoder follow the section 2_3 order`() {
        val v1 = hex(positives.single { it["case_id"] == "V1" }["id_hex"])
        fun code(bytes: ByteArray) = assertFailsWith<AccountIdCommitmentException> { AccountIdBytes.parse(bytes) }.code
        // The header is checked before the length; ext before class before version before norm_version.
        assertEquals("ERR_INVALID_LENGTH", code(byteArrayOf()))
        assertEquals("ERR_UNEXPECTED_EXTENSION_FLAG", code(byteArrayOf(0x3F)))
        assertEquals("ERR_UNKNOWN_ADDRESS_CLASS", code(byteArrayOf(0x3E)))
        assertEquals("ERR_INVALID_HEADER_VERSION", code(byteArrayOf(0x22)))
        assertEquals("ERR_INVALID_NORM_VERSION", code(byteArrayOf(0x02)))
        assertEquals("ERR_INVALID_LENGTH", code(byteArrayOf(0x04)))
        assertEquals("ERR_INVALID_CURVE_BYTE", code(byteArrayOf(0x14, 0x01) + v1.copyOfRange(2, 50)))
        AccountIdBytes.parse(byteArrayOf(0x04, 0xFF.toByte()) + v1.copyOfRange(2, 50))

        fun hexCode(text: String) =
            assertFailsWith<AccountIdCommitmentException> { AccountIdBytes.fromCanonicalHex(text) }.code
        assertEquals("ERR_INVALID_HEX_ADDRESS", hexCode("0401"))
        assertEquals("ERR_INVALID_HEX_ADDRESS", hexCode("0x040"))
        assertEquals("ERR_INVALID_HEX_ADDRESS", hexCode("0X04"))
        assertEquals("ERR_INVALID_LENGTH", hexCode("0x"))
        assertEquals("ERR_INVALID_NORM_VERSION", hexCode("0x0201"))
        assertEquals("ERR_INVALID_LENGTH", hexCode("0x0401"))
    }

    @Test
    fun `text decoder refuses another chain and non-canonical spellings`() {
        val v1 = positives.single { it["case_id"] == "V1" }
        val sora = map(v1["i105"])["sora"] as String
        val test = (discriminants["test"] as Long).toInt()
        assertEquals(
            "ERR_UNEXPECTED_NETWORK_PREFIX",
            assertFailsWith<AccountIdCommitmentException> { AccountIdBytes.fromI105(sora, test) }.code,
        )
        assertEquals(
            "ERR_MISSING_I105_SENTINEL",
            assertFailsWith<AccountIdCommitmentException> { AccountIdBytes.fromI105("x" + sora, null) }.code,
        )
        assertFailsWith<IllegalArgumentException> { AccountIdBytes.parse(hex(v1["id_hex"])).toI105(0x10000) }
    }

    @Test
    fun `IDs order by their bytes and copy their inputs`() {
        val ids = positives.map { AccountIdBytes.parse(hex(it["id_hex"])) }
        val sorted = ids.sorted()
        assertTrue(sorted.takeWhile { it.accountClass == AccountIdClass.SINGLE_KEY }.size == 6)
        assertEquals(AccountIdClass.PROTOCOL, sorted.last().accountClass)
        val bytes = hex(positives.first()["id_hex"])
        val id = AccountIdBytes.parse(bytes)
        bytes[2] = (bytes[2] + 1).toByte()
        id.bytes[3] = 0
        assertContentEquals(hex(positives.first()["id_hex"]), id.bytes)
    }

    private fun assertWitnessDoesNotBind(admission: Map<*, *>?, authority: AccountIdBytes) {
        if (admission == null) return
        val witness = map(admission["witness"])
        val computed = when (witness["kind"]) {
            "single" -> {
                val (algorithm, key) = witness["key_from"]?.let { from ->
                    val controller = map(positives.single { it["case_id"] == from }["controller"])
                    controller["algorithm"] as String to hex(controller["public_key_hex"])
                } ?: (witness["algorithm"] as String to hex(witness["public_key_hex"]))
                AccountIdBytes.singleKey(algorithm, key)
            }
            "multisig" -> {
                val controller = map(positives.single { it["case_id"] == witness["members_from"] }["controller"])
                AccountIdBytes.multisig(1, (controller["threshold"] as Long).toInt(), membersOf(controller))
            }
            else -> error("unknown witness kind")
        }
        assertNotEquals(authority, computed, admission["case_id"] as String)
    }

    private fun authorityBytes(case: Map<*, *>): ByteArray {
        val authority = case["authority"]
        val referenced = positives.firstOrNull { it["case_id"] == authority }
            ?: negatives.single { it["case_id"] == authority }
        return hex(referenced[if (referenced.containsKey("id_hex")) "id_hex" else "input_hex"])
    }

    private fun assertCode(case: Map<*, *>, block: () -> Unit) {
        val failure = assertFailsWith<AccountIdCommitmentException>(case["case_id"] as String) { block() }
        assertEquals(case["expected_error"], failure.code, case["case_id"] as String)
    }

    private fun preimageOf(case: Map<*, *>): ByteArray {
        val protocol = case["protocol"] as Map<*, *>?
        if (protocol != null) {
            return AccountIdCommitment.protocolPreimage(
                hex(protocol["domain_hex"]),
                list<String>(protocol["fields_hex"]).map(::hex),
            )
        }
        val controller = map(case["controller"])
        return when (controller["kind"]) {
            "single" -> AccountIdCommitment.singleKeyPreimage(
                controller["algorithm"] as String,
                hex(controller["public_key_hex"]),
            )
            else -> AccountIdCommitment.multisigPreimage(
                (controller["version"] as Long).toInt(),
                (controller["threshold"] as Long).toInt(),
                membersOf(controller),
            )
        }
    }

    private fun idOf(case: Map<*, *>): AccountIdBytes {
        val protocol = case["protocol"] as Map<*, *>?
        if (protocol != null) {
            return AccountIdBytes.protocol(hex(protocol["domain_hex"]), list<String>(protocol["fields_hex"]).map(::hex))
        }
        val controller = map(case["controller"])
        return when (controller["kind"]) {
            "single" -> AccountIdBytes.singleKey(controller["algorithm"] as String, hex(controller["public_key_hex"]))
            else -> AccountIdBytes.multisig(
                (controller["version"] as Long).toInt(),
                (controller["threshold"] as Long).toInt(),
                membersOf(controller),
            )
        }
    }

    private fun membersOf(controller: Map<*, *>): List<AccountIdCommitmentMember> =
        list<Map<*, *>>(controller["members"]).map {
            AccountIdCommitmentMember(it["algorithm"] as String, hex(it["public_key_hex"]), (it["weight"] as Long).toInt())
        }

    private fun className(accountClass: AccountIdClass): String = when (accountClass) {
        AccountIdClass.SINGLE_KEY -> "single"
        AccountIdClass.MULTISIG -> "multisig"
        AccountIdClass.PROTOCOL -> "protocol"
    }

    private companion object {
        fun loadFixture(): Map<*, *> {
            val path = "fixtures/account/id_commitment_vectors.json"
            val file = generateSequence(File(".").canonicalFile) { it.parentFile }
                .map { File(it, path) }
                .first(File::isFile)
            return JsonParser.parse(file.readText(Charsets.UTF_8)) as Map<*, *>
        }

        fun map(value: Any?): Map<*, *> = value as Map<*, *>

        @Suppress("UNCHECKED_CAST")
        fun <T> list(value: Any?): List<T> = value as List<T>

        fun hex(value: Any?): ByteArray {
            val text = value as String
            require(text.length % 2 == 0)
            return ByteArray(text.length / 2) { text.substring(2 * it, 2 * it + 2).toInt(16).toByte() }
        }
    }
}
