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
                assertEquals(id, AccountIdBytes.fromI105ForDiscriminant(literal, discriminant), "$caseId $sentinel")
                val decoded = AccountIdBytes.fromI105(literal)
                assertEquals(discriminant, decoded.discriminant, "$caseId $sentinel")
                assertEquals(id, decoded.id, "$caseId $sentinel")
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
                    } else {
                        assertEquals("error", case["outcome"], caseId)
                        assertCode(case) { AccountIdBytes.parse(input) }
                    }
                    checked.add(caseId)
                }
                "i105" -> {
                    val discriminant = (case["chain_discriminant"] as Long).toInt()
                    assertCode(case) { AccountIdBytes.fromI105ForDiscriminant(case["input"] as String, discriminant) }
                    checked.add(caseId)
                }
                "hex" -> {
                    assertCode(case) { AccountIdBytes.fromCanonicalHex(case["input"] as String) }
                    checked.add(caseId)
                }
                "admission" -> Unit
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

    /**
     * Section 5.3 steps without a transaction, as the Rust vector test checks them: W1 (the
     * authority's class), W2 (the witness class), W3 (the witness commitment) and W4 (the binding).
     * W2b (N18, N19) is the node's multisig bundle check on a signed transaction; here only its
     * precondition is checked, that the witness itself binds to the authority.
     */
    @Test
    fun `admission vectors refuse their witness binding`() {
        val steps = mutableMapOf<String, String>()
        for (case in negatives) {
            val caseId = case["case_id"] as String
            val admission = if (case["layer"] == "admission") case else case["admission"] as Map<*, *>? ?: continue
            val authority = AccountIdBytes.parse(authorityBytes(admission))
            val witness = map(admission["witness"])
            val step = admission["expected_step"] as String
            steps[caseId] = step
            when (step) {
                "W1" -> assertEquals(AccountIdClass.PROTOCOL, authority.accountClass, caseId)
                "W2" -> assertNotEquals(witnessClass(witness), authority.accountClass, caseId)
                "W3" -> {
                    val failure = assertFailsWith<IllegalArgumentException>(caseId) { witnessId(witness) }
                    assertEquals("multisig members are not in canonical order or repeat a key", failure.message, caseId)
                    val forbidden = admission["forbidden_id_hex"] as String
                    assertTrue(positives.none { it["id_hex"] == forbidden }, caseId)
                }
                "W4" -> {
                    assertEquals(witnessClass(witness), authority.accountClass, caseId)
                    assertNotEquals(authority, witnessId(witness), caseId)
                }
                "W2b" -> assertEquals(authority, witnessId(witness), caseId)
                else -> error("unknown step in $caseId")
            }
        }
        assertEquals(
            mapOf(
                "N13" to "W4", "N14" to "W4", "N15" to "W3", "N16" to "W1", "N17" to "W2",
                "N18" to "W2b", "N19" to "W2b", "N20" to "W4",
            ),
            steps,
        )
    }

    @Test
    fun `sentinels round-trip and another chain is refused after decoding`() {
        val id = AccountIdBytes.parse(hex(positive("V1")["id_hex"]))
        val protocol = AccountIdBytes.parse(hex(positive("V7")["id_hex"]))
        val sora = id.toI105(discriminant("sora"))
        assertEquals("ERR_UNEXPECTED_NETWORK_PREFIX", code { AccountIdBytes.fromI105ForDiscriminant(sora, discriminant("test")) })
        assertTrue(id.toI105(0).startsWith("devQ"))
        assertEquals(I105AccountId(0, id), AccountIdBytes.fromI105(id.toI105(0)))
        for (discriminant in listOf(42, 421, 7, 65_535)) {
            for (account in listOf(id, protocol)) {
                val literal = account.toI105(discriminant)
                assertTrue(literal.startsWith("n$discriminant"), literal)
                assertEquals(I105AccountId(discriminant, account), AccountIdBytes.fromI105(literal), literal)
                assertEquals(account, AccountIdBytes.fromI105ForDiscriminant(literal, discriminant), literal)
            }
            // A protocol ID's first base-105 digit is 1, spelled "2": its payload starts with a
            // digit, which a greedy reading of the sentinel would take as one more sentinel digit.
            assertEquals('2', protocol.toI105(discriminant)["n$discriminant".length])
        }
        assertEquals("ERR_UNEXPECTED_NETWORK_PREFIX", code { AccountIdBytes.fromI105ForDiscriminant(id.toI105(421), 42) })
        val test = map(positive("V1")["i105"])["test"] as String
        val corrupted = test.dropLast(1) + (if (test.endsWith("2")) "3" else "2")
        assertEquals("ERR_CHECKSUM_MISMATCH", code { AccountIdBytes.fromI105ForDiscriminant(corrupted, discriminant("sora")) })
        assertFailsWith<IllegalArgumentException> { id.toI105(0x10000) }
        assertFailsWith<IllegalArgumentException> { AccountIdBytes.fromI105ForDiscriminant(sora, 0x10000) }
    }

    @Test
    fun `text errors follow section 2_4`() {
        val sora = map(positive("V1")["i105"])["sora"] as String
        fun decode(literal: String) = code { AccountIdBytes.fromI105(literal) }
        assertEquals("ERR_MISSING_I105_SENTINEL", decode(sora.substring(4)))
        assertEquals("ERR_MISSING_I105_SENTINEL", decode("x$sora"))
        assertEquals("ERR_I105_TOO_SHORT", decode("sora"))
        assertEquals("ERR_I105_TOO_SHORT", decode("soraQ"))
        // A numeric spelling with a leading zero is no sentinel.
        assertEquals("ERR_MISSING_I105_SENTINEL", decode(sora.replaceFirst("sora", "n0753")))
        assertEquals("ERR_INVALID_I105_CHAR", decode(sora.dropLast(1) + "0"))
        val bound = AccountIdCommitment.MAX_I105_PAYLOAD_SYMBOLS
        assertEquals("ERR_DECODE_RESOURCE_LIMIT", decode("sora" + "2".repeat(bound + 1)))
        // The bound is checked before the alphabet.
        assertEquals("ERR_DECODE_RESOURCE_LIMIT", decode("sora" + "0".repeat(bound + 1)))
    }

    @Test
    fun `the resource bound is inclusive and counted in code points`() {
        val bound = AccountIdCommitment.MAX_I105_PAYLOAD_SYMBOLS
        assertEquals(16_384, bound)
        fun decode(literal: String) = code { AccountIdBytes.fromI105(literal) }
        assertEquals("ERR_CHECKSUM_MISMATCH", decode("sora" + "2".repeat(bound)))
        assertEquals("ERR_DECODE_RESOURCE_LIMIT", decode("sora" + "2".repeat(bound + 1)))
        // Code points, not UTF-8 bytes: 6,000 kana are 18,000 bytes.
        assertEquals("ERR_CHECKSUM_MISMATCH", decode("sora" + "ｲ".repeat(6_000)))
        assertEquals("ERR_DECODE_RESOURCE_LIMIT", decode("sora" + "ｲ".repeat(bound + 1)))
        // Code points, not UTF-16 units: a symbol outside the basic multilingual plane is one.
        assertEquals("ERR_INVALID_I105_CHAR", decode("sora" + "2".repeat(bound - 1) + "\uD83D\uDE00"))
    }

    @Test
    fun `numeric sentinels meet the resource bound before any conversion`() {
        // In "n42..." the reading n4 has the longest payload, one symbol more than n42.
        val bound = AccountIdCommitment.MAX_I105_PAYLOAD_SYMBOLS
        val over = "n42" + "2".repeat(bound)
        assertEquals("ERR_DECODE_RESOURCE_LIMIT", code { AccountIdBytes.fromI105ForDiscriminant(over, 42) })
        assertEquals("ERR_DECODE_RESOURCE_LIMIT", code { AccountIdBytes.fromI105(over) })
        val atBound = "n42" + "2".repeat(bound - 1)
        assertEquals("ERR_CHECKSUM_MISMATCH", code { AccountIdBytes.fromI105(atBound) })
        assertEquals("ERR_CHECKSUM_MISMATCH", code { AccountIdBytes.fromI105ForDiscriminant(atBound, 42) })
    }

    @Test
    fun `one long reading is converted, the expected one, else the first`() {
        // The payload after n42 is a valid checksum over 60 bytes with the retired header 0x02;
        // the readings n4, n429 and n4294 fail their checksum. Every reading is long, so which
        // one is converted decides the error.
        val literal = "n4294YGqhuﾀｿybｹｴjTﾍｹﾒﾂﾀbﾒｾﾛRVｹｷｺ1VﾂNｱC2AEｻpgPRﾀﾗfYvｵ7oﾍｶxｺｹﾆｷWｻDYGKhNBﾙﾉkpPQ9SQW"
        assertEquals(77, literal.codePointCount(0, literal.length) - 3)
        assertEquals("ERR_CHECKSUM_MISMATCH", code { AccountIdBytes.fromI105(literal) })
        assertEquals("ERR_INVALID_NORM_VERSION", code { AccountIdBytes.fromI105ForDiscriminant(literal, 42) })
        assertEquals("ERR_CHECKSUM_MISMATCH", code { AccountIdBytes.fromI105ForDiscriminant(literal, 4) })
        assertEquals("ERR_CHECKSUM_MISMATCH", code { AccountIdBytes.fromI105ForDiscriminant(literal, 7) })
    }

    @Test
    fun `a numeric retired literal reports its normalization version`() {
        // N7 under the sentinel n123: n1 and n12 fail their checksum, n123 decodes to the retired
        // header byte. The expected reading's text error comes first, then parser errors.
        val retired = negative("N7")["input"] as String
        assertTrue(retired.startsWith("sora"))
        val respelled = retired.replaceFirst("sora", "n123")
        assertEquals("ERR_INVALID_NORM_VERSION", code { AccountIdBytes.fromI105(respelled) })
        assertEquals("ERR_INVALID_NORM_VERSION", code { AccountIdBytes.fromI105ForDiscriminant(respelled, 123) })
        assertEquals("ERR_CHECKSUM_MISMATCH", code { AccountIdBytes.fromI105ForDiscriminant(respelled, 1) })
        // n753 spells the named chain sora as a number, so it is no reading.
        assertEquals("ERR_CHECKSUM_MISMATCH", code { AccountIdBytes.fromI105(retired.replaceFirst("sora", "n753")) })
    }

    @Test
    fun `two IDs under two sentinels are ambiguous`() {
        val single = AccountIdBytes.parse(hex(positive("V1")["id_hex"]))
        val protocol = AccountIdBytes.parse(hex(positive("V7")["id_hex"]))
        val both = listOf(
            NumericCandidate(4, NumericReading.Id(protocol)),
            NumericCandidate(42, NumericReading.Id(single)),
            null, null, null,
        )
        for (expected in listOf(null, 4, 42)) {
            assertEquals("ERR_UNSUPPORTED_ADDRESS_FORMAT", code { AccountIdI105Text.resolveNumericReadings(both, expected) })
        }
        val one = listOf(
            NumericCandidate(4, NumericReading.Undecodable(refusal("ERR_CHECKSUM_MISMATCH"))),
            NumericCandidate(42, NumericReading.Id(single)),
            null, null, null,
        )
        assertEquals(I105AccountId(42, single), AccountIdI105Text.resolveNumericReadings(one, 4))
    }

    @Test
    fun `numeric errors prefer the expected reading, then parser errors`() {
        val readings = listOf(
            NumericCandidate(4, NumericReading.Undecodable(refusal("ERR_CHECKSUM_MISMATCH"))),
            NumericCandidate(42, NumericReading.Refused(refusal("ERR_INVALID_NORM_VERSION"))),
            NumericCandidate(422, NumericReading.Unread),
            NumericCandidate(4222, NumericReading.Undecodable(refusal("ERR_INVALID_I105_CHAR"))),
            null,
        )
        fun resolved(list: List<NumericCandidate?>, expected: Int?) =
            code { AccountIdI105Text.resolveNumericReadings(list, expected) }
        for (expected in listOf(null, 42, 422)) {
            assertEquals("ERR_INVALID_NORM_VERSION", resolved(readings, expected))
        }
        assertEquals("ERR_INVALID_I105_CHAR", resolved(readings, 4222))
        assertEquals("ERR_CHECKSUM_MISMATCH", resolved(listOf(readings[0], readings[3], null, null, null), null))
        assertEquals("ERR_MISSING_I105_SENTINEL", resolved(listOf(null, null, null, null, null), null))
    }

    @Test
    fun `no literal reads as an ID under two sentinels`() {
        // The 66-symbol reading must be a protocol ID, whose first digit is 1; the 65-symbol
        // reading is its other 59 digits, whose header byte is 0x02 or 0x03, which no class has.
        for (digest in listOf(0x00, 0xFF)) {
            val bytes = byteArrayOf(AccountIdClass.PROTOCOL.header.toByte(), 0) + ByteArray(48) { digest.toByte() }
            val literal = AccountIdBytes.parse(bytes).toI105(42)
            val digits = literal.substring(3).map { checkNotNull(lookupI105Digit(it.toString())) }.dropLast(6)
            assertEquals(60, digits.size)
            assertEquals(1, digits.first())
            assertContentEquals(bytes, AccountIdI105Text.bytesOfBase105(digits.toIntArray()))
            val rest = AccountIdI105Text.bytesOfBase105(digits.drop(1).toIntArray())
            assertEquals(50, rest.size)
            assertTrue(rest[0].toInt() == 0x02 || rest[0].toInt() == 0x03)
            assertFailsWith<AccountIdCommitmentException> { AccountIdBytes.parse(rest) }
        }
    }

    @Test
    fun `base-105 conversion keeps leading zero bytes`() {
        assertContentEquals(ByteArray(3), AccountIdI105Text.bytesOfBase105(IntArray(3)))
        assertContentEquals(byteArrayOf(0, 0, 1), AccountIdI105Text.bytesOfBase105(intArrayOf(0, 0, 1)))
        assertContentEquals(byteArrayOf(0, 0x69), AccountIdI105Text.bytesOfBase105(intArrayOf(0, 1, 0)))
        assertContentEquals(ByteArray(0), AccountIdI105Text.bytesOfBase105(IntArray(0)))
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

    /** The ID a witness commits to; throws the input error of a malformed witness. */
    private fun witnessId(witness: Map<*, *>): AccountIdBytes = when (witness["kind"]) {
        "single" -> {
            val from = witness["key_from"] as String?
            if (from != null) {
                val controller = map(positive(from)["controller"])
                AccountIdBytes.singleKey(controller["algorithm"] as String, hex(controller["public_key_hex"]))
            } else {
                AccountIdBytes.singleKey(witness["algorithm"] as String, hex(witness["public_key_hex"]))
            }
        }
        "multisig" -> {
            val controller = map(positive(witness["members_from"] as String)["controller"])
            val canonical = membersOf(controller)
            val order = witness["member_order"]?.let { list<String>(it) }
            val members = order?.map { name -> canonical.single { it.algorithm == name } } ?: canonical
            AccountIdBytes.multisig(
                (controller["version"] as Long).toInt(),
                (controller["threshold"] as Long).toInt(),
                members,
            )
        }
        else -> error("unknown witness kind")
    }

    private fun witnessClass(witness: Map<*, *>): AccountIdClass = when (witness["kind"]) {
        "single" -> AccountIdClass.SINGLE_KEY
        "multisig" -> AccountIdClass.MULTISIG
        else -> error("unknown witness kind")
    }

    private fun positive(caseId: String): Map<*, *> = positives.single { it["case_id"] == caseId }

    private fun negative(caseId: String): Map<*, *> = negatives.single { it["case_id"] == caseId }

    private fun discriminant(sentinel: String): Int = (discriminants[sentinel] as Long).toInt()

    /** The `ERR_*` code [block] throws. */
    private fun code(block: () -> Unit): String = assertFailsWith<AccountIdCommitmentException> { block() }.code

    private fun refusal(code: String) = AccountIdCommitmentException(code, code)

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
