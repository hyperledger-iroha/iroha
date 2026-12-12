package org.hyperledger.iroha.sdk.address

import java.io.File
import java.math.BigInteger
import java.nio.file.Files
import java.util.concurrent.TimeUnit
import org.bouncycastle.math.ec.rfc8032.Ed25519
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.norito.Varint
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** Shared positive vectors generated and independently decoded by the Rust model owner. */
internal object NativeAccountFixtures {
    val positives: List<Map<*, *>> by lazy {
        val file = generateSequence(File(".").canonicalFile) { it.parentFile }
            .map { File(it, "fixtures/account/multisig_wire_v1.json") }.first(File::isFile)
        val fixture = JsonParser.parse(file.readText(Charsets.UTF_8)) as Map<*, *>
        check(fixture["schema"] == "iroha.account.multisig-wire.v1")
        (fixture["positive"] as List<*>).map { it as Map<*, *> }.also { check(it.size == 16) }
    }

    /** `fixtures/account/id_commitment_vectors.json` (`specs/account_id_commitment.md` section 10). */
    val commitmentVectors: Map<*, *> by lazy {
        val file = generateSequence(File(".").canonicalFile) { it.parentFile }
            .map { File(it, "fixtures/account/id_commitment_vectors.json") }.first(File::isFile)
        (JsonParser.parse(file.readText(Charsets.UTF_8)) as Map<*, *>).also {
            check(it["schema"] == "iroha.account.id-commitment-vectors.v1")
        }
    }

    val commitmentPositives: List<Map<*, *>> by lazy {
        (commitmentVectors["positive"] as List<*>).map { it as Map<*, *> }.also { check(it.size == 10) }
    }

    val commitmentNegatives: List<Map<*, *>> by lazy {
        (commitmentVectors["negative"] as List<*>).map { it as Map<*, *> }
    }

    /** Sentinel name to chain discriminant (`sora` 753, `test` 369). */
    val commitmentDiscriminants: Map<String, Int> by lazy {
        ((commitmentVectors["layout"] as Map<*, *>)["chain_discriminants"] as Map<*, *>)
            .entries.associate { (name, value) -> name as String to (value as Number).toInt() }
    }

    fun bytes(value: String): ByteArray =
        value.removePrefix("0x").chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    /** Test-data construction only; bypasses no SDK admission and never validates an identity. */
    fun independentSoraI105(canonical: ByteArray): String = independentI105(canonical, "sora")

    /** As [independentSoraI105], with a named [sentinel]. */
    fun independentI105(canonical: ByteArray, sentinel: String): String {
        require(canonical.isNotEmpty() && canonical[0] != 0.toByte())
        val alphabet = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz" +
            "ｲﾛﾊﾆﾎﾍﾄﾁﾘﾇﾙｦﾜｶﾖﾀﾚｿﾂﾈﾅﾗﾑｳヰﾉｵｸﾔﾏｹﾌｺｴﾃｱｻｷﾕﾒﾐｼヱﾋﾓｾｽ"
        check(alphabet.length == 105)
        val radix = BigInteger.valueOf(105)
        var integer = BigInteger(1, canonical)
        val digits = StringBuilder()
        while (integer.signum() != 0) {
            val divided = integer.divideAndRemainder(radix)
            digits.append(alphabet[divided[1].toInt()])
            integer = divided[0]
        }
        // Build the checksum words directly from bit positions, independently of
        // the production encoder's rolling accumulator and base-conversion code.
        val words = mutableListOf<Int>()
        val hrp = "snx"
        words.addAll(hrp.map { it.code ushr 5 })
        words.add(0)
        words.addAll(hrp.map { it.code and 31 })
        for (offset in 0 until canonical.size * 8 step 5) {
            var word = 0
            for (bit in offset until offset + 5) {
                val value = if (bit < canonical.size * 8)
                    (canonical[bit / 8].toInt() ushr (7 - bit % 8)) and 1 else 0
                word = (word shl 1) or value
            }
            words.add(word)
        }
        repeat(6) { words.add(0) }
        val generators = intArrayOf(0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3)
        var checksum = 1
        for (word in words) {
            val top = checksum ushr 25
            checksum = ((checksum and 0x1ffffff) shl 5) xor word
            for (bit in generators.indices) {
                if (((top ushr bit) and 1) != 0) checksum = checksum xor generators[bit]
            }
        }
        checksum = checksum xor 0x2bc830a3
        return buildString {
            append(sentinel)
            append(digits.reverse())
            for (shift in 25 downTo 0 step 5) append(alphabet[(checksum ushr shift) and 31])
        }
    }

    fun singleKey(name: String): ByteArray {
        val vector = positives.single { it["name"] == name }
        val key = bytes(vector["public_key_hex"] as String)
        val expected = bytes(vector["canonical_address_hex"] as String)
        check(AccountIdBytes.singleKey(name, key).bytes.contentEquals(expected))
        return key
    }
}

private fun className(accountClass: AccountIdClass): String = when (accountClass) {
    AccountIdClass.SINGLE_KEY -> "single"
    AccountIdClass.MULTISIG -> "multisig"
    AccountIdClass.PROTOCOL -> "protocol"
}

/** Every successful public account/key boundary must execute the complete native validator. */
class AccountAddressNativeTest {
    @Test
    fun independentI105FixtureEncoderMatchesEveryRustPositiveLiteral() {
        for (vector in NativeAccountFixtures.positives) {
            val raw = NativeAccountFixtures.bytes(vector["canonical_address_hex"] as String)
            assertEquals(vector["i105"], NativeAccountFixtures.independentSoraI105(raw), vector["name"] as String)
        }
    }

    @Test
    fun rawCanonicalInputBoundIsCheckedBeforeCopyingOrNativeAllocation() {
        for (size in listOf(0, -1, 64 * 1024 * 1024 + 1, Int.MAX_VALUE)) {
            val error = assertFailsWith<AccountAddressException> { AccountAddressNative.requireCanonicalSize(size) }
            assertEquals(AccountAddressErrorCode.INVALID_LENGTH, error.code)
        }
        for (size in listOf(1, 64 * 1024 * 1024)) AccountAddressNative.requireCanonicalSize(size)
        for (size in listOf(0, -1, 65536, Int.MAX_VALUE)) {
            val error = assertFailsWith<AccountAddressException> { AccountAddressNative.requireSingleSize(1, size) }
            assertEquals(AccountAddressErrorCode.INVALID_PUBLIC_KEY, error.code)
        }
        for (curve in listOf(-1, 0, 257, 65537)) {
            assertFailsWith<AccountAddressException> { AccountAddressNative.requireSingleSize(curve, 32) }
        }
        for (size in listOf(1, 65535)) AccountAddressNative.requireSingleSize(1, size)
    }

    @Test
    fun multihashLengthsCannotWrapOrTruncateAndMalformedVarintsReturnNull() {
        val keyHex = NativeAccountFixtures.singleKey("ed25519").joinToString("") { "%02x".format(it.toInt() and 255) }
        for (literal in listOf("", "ed01", "ed0180", "ed01a000$keyHex", "ed0100$keyHex",
            "ed01a0808080808080808001$keyHex", "ed01ffffffffffffffffff01$keyHex",
            "ed01a080808010$keyHex", "ed01" + "80".repeat(11) + keyHex,
            "0".repeat(2 * (65535 + 20) + 33))) {
            assertNull(decodePublicKeyLiteral(literal))
        }
        assertNull(decodeCompactPublicKeyPayload(ByteArray(65537)))
    }

    /**
     * Every positive vector of `fixtures/account/id_commitment_vectors.json` round-trips through
     * every public entry point: its 50 ID bytes, its canonical hex and its I105 literal for each
     * chain, and its controller rebuilds the same ID. The ID holds no key, so the single-key
     * codecs run on the vector's key, not on anything read out of the ID.
     */
    @Test
    fun commitmentVectorsRoundTripThroughEveryPublicAddressEntryPoint() {
        val discriminants = NativeAccountFixtures.commitmentDiscriminants
        assertEquals(mapOf("sora" to 753, "test" to 369), discriminants)
        for (vector in NativeAccountFixtures.commitmentPositives) {
            val name = vector["case_id"] as String
            val raw = NativeAccountFixtures.bytes(vector["id_hex"] as String)
            val canonicalHex = vector["canonical_hex"] as String
            val literals = vector["i105"] as Map<*, *>
            val entries = mutableListOf(AccountAddress.fromCanonicalBytes(raw))
            for ((sentinel, discriminant) in discriminants) {
                val literal = literals[sentinel] as String
                assertEquals(literal, NativeAccountFixtures.independentI105(raw, sentinel), name)
                entries += AccountAddress.fromI105(literal, discriminant)
                entries += AccountAddress.fromI105(literal, null)
                entries += AccountAddress.parseEncoded(literal, discriminant)
                assertEquals(discriminant, AccountAddress.detectI105Discriminant(literal), name)
            }
            for (address in entries) {
                assertContentEquals(raw, address.canonicalBytes, name)
                assertEquals(canonicalHex, address.canonicalHex(), name)
                for ((sentinel, discriminant) in discriminants) {
                    assertEquals(literals[sentinel], address.toI105(discriminant), name)
                }
                assertEquals(entries.first(), address, name)
                assertEquals(vector["class"], className(AccountIdCodec.accountClass(address)), name)
            }
            val account = entries.first()
            val controller = vector["controller"] as Map<*, *>?
            when (controller?.get("kind")) {
                "single" -> {
                    val algorithm = controller["algorithm"] as String
                    val curve = (controller["curve_id"] as Number).toInt()
                    val key = NativeAccountFixtures.bytes(controller["public_key_hex"] as String)
                    assertEquals(algorithm, AccountIdCodec.singleKeyAlgorithm(account), name)
                    assertEquals(account, AccountAddress.fromAccount(key, algorithm), name)
                    assertTrue(AccountIdCodec.bindsSingleKey(account, algorithm, key), name)
                    assertContentEquals(key, PublicKeyPayload(curve, key).keyBytes, name)
                    val encoded = encodePublicKeyMultihash(curve, key)
                    assertContentEquals(key, assertNotNull(decodePublicKeyLiteral(encoded), name).keyBytes, name)
                    val compact = compactPublicKeyPayload(curve, key)
                    assertContentEquals(key, assertNotNull(decodeCompactPublicKeyPayload(compact), name).keyBytes, name)
                }
                "multisig" -> {
                    assertNull(AccountIdCodec.singleKeyAlgorithm(account), name)
                    val members = (controller["members"] as List<*>).map {
                        val member = it as Map<*, *>
                        MultisigMemberPayload(
                            (member["curve_id"] as Number).toInt(),
                            (member["weight"] as Number).toInt(),
                            NativeAccountFixtures.bytes(member["public_key_hex"] as String),
                        )
                    }
                    for (order in listOf(members, members.reversed())) {
                        val policy = MultisigPolicyPayload.of(
                            (controller["version"] as Number).toInt(),
                            (controller["threshold"] as Number).toInt(),
                            order,
                        )
                        assertEquals(account, AccountAddress.fromMultisigPolicy(policy), name)
                    }
                }
                else -> {
                    assertEquals(AccountIdClass.PROTOCOL, AccountIdCodec.accountClass(account), name)
                    assertNull(AccountIdCodec.singleKeyAlgorithm(account), name)
                }
            }
            val snapshot = raw.copyOf()
            val address = AccountAddress.fromCanonicalBytes(raw)
            raw.fill(0)
            address.canonicalBytes.fill(0)
            assertContentEquals(snapshot, address.canonicalBytes, name)
            val trailing = assertFailsWith<AccountAddressException>(name) { AccountAddress.fromCanonicalBytes(snapshot + 0) }
            assertEquals(AccountAddressErrorCode.INVALID_LENGTH, trailing.code, name)
        }
    }

    /** IDs the parser accepts whose curve no witness can bind still parse (section 2.3). */
    @Test
    fun commitmentVectorsThatOnlyParseAreAccounts() {
        val parses = NativeAccountFixtures.commitmentNegatives.filter { it["outcome"] == "parses" }
        assertEquals(listOf("N10", "N13", "N14"), parses.map { it["case_id"] })
        for (vector in parses) {
            val name = vector["case_id"] as String
            val raw = NativeAccountFixtures.bytes(vector["input_hex"] as String)
            val account = AccountAddress.fromCanonicalBytes(raw)
            val parsed = vector["parsed"] as Map<*, *>
            assertEquals(parsed["class"], className(AccountIdCodec.accountClass(account)), name)
            assertEquals((parsed["curve_id"] as Number).toInt(), account.idBytes.curveId, name)
            assertEquals(
                AccountIdCommitment.algorithmOfCurveId((parsed["curve_id"] as Number).toInt()),
                AccountIdCodec.singleKeyAlgorithm(account),
                name,
            )
        }
    }

    @Test
    fun malformedKeysCannotEnterAddressesPoliciesOrPublicKeyCodecs() {
        // Missing JNI must fail this test before any malformed-key rejection can
        // be credited as complete cryptographic admission coverage.
        val positive = NativeAccountFixtures.commitmentPositives.first()
        val admitted = AccountAddress.fromI105((positive["i105"] as Map<*, *>)["sora"] as String, 753)
        assertContentEquals(NativeAccountFixtures.bytes(positive["id_hex"] as String), admitted.canonicalBytes)
        val badKeys = mutableListOf(
            1 to (byteArrayOf(1) + ByteArray(31)),
            1 to ByteArray(32) { 0xff.toByte() },
            4 to (byteArrayOf(2) + ByteArray(32) { 0xff.toByte() }),
            3 to ByteArray(48) { 0xff.toByte() },
            5 to ByteArray(96) { 0xff.toByte() },
            2 to ByteArray(1952),
            15 to (byteArrayOf(0, 0, 4) + ByteArray(64) { 0xff.toByte() }),
        )
        for (curve in 10..14) badKeys += curve to ByteArray(if (curve < 13) 64 else 128) { 0xff.toByte() }
        assertEquals(12, badKeys.size)
        val codes = mapOf(1 to 0xedL, 2 to 0xeeL, 3 to 0xeaL, 4 to 0xe7L, 5 to 0xebL,
            10 to 0x1200L, 11 to 0x1201L, 12 to 0x1202L, 13 to 0x1203L, 14 to 0x1204L, 15 to 0x1306L)
        val tags = mapOf(1 to 0, 4 to 1, 3 to 2, 5 to 3, 2 to 4, 10 to 5, 11 to 6,
            12 to 7, 13 to 8, 14 to 9, 15 to 10)
        // An account ID holds no key, so a malformed key is refused where an ID is built from it.
        for ((curve, key) in badKeys) {
            val algorithm = assertNotNull(algorithmForCurveId(curve))
            for (construct in listOf<() -> Unit>(
                { AccountAddress.fromAccount(key, algorithm) },
                { PublicKeyPayload(curve, key) },
                { encodePublicKeyMultihash(curve, key) },
                { compactPublicKeyPayload(curve, key) },
                { AccountAddress.fromMultisigPolicy(MultisigPolicyPayload.of(1, 1,
                    listOf(MultisigMemberPayload(curve, 1, key)))) },
            )) {
                val error = assertFailsWith<AccountAddressException>("curve $curve", construct)
                assertEquals(AccountAddressErrorCode.INVALID_PUBLIC_KEY, error.code, "curve $curve")
            }
            val multihash = Varint.encode(codes.getValue(curve)) + Varint.encode(key.size.toLong()) + key
            assertNull(decodePublicKeyLiteral(multihash.joinToString("") { "%02x".format(it.toInt() and 255) }))
            assertNull(decodeCompactPublicKeyPayload(byteArrayOf(tags.getValue(curve).toByte()) + key))
        }
    }

    @Test
    fun accountLiteralsRejectAsciiAndUnicodePaddingWithoutNormalization() {
        val literal = (NativeAccountFixtures.commitmentPositives.first()["i105"] as Map<*, *>)["sora"] as String
        for (padding in listOf(" ", "\t", "\n", "\u00a0", "\u2003", "\u3000")) {
            for (value in listOf(padding + literal, literal + padding)) {
                assertFailsWith<AccountAddressException> { AccountAddress.fromI105(value, 753) }
                assertFailsWith<AccountAddressException> { AccountAddress.parseEncoded(value, 753) }
            }
        }
    }
}

/** Tests native absence in a fresh JVM, independently of the parent JVM's loaded library. */
class AccountAddressNativeUnavailableTest {
    @Test
    fun everyPublicAdmissionBoundaryFailsExplicitlyWithoutNativeOwner() {
        val directory = Files.createTempDirectory("iroha-account-native-absent-").toFile()
        try {
            val output = File(directory, "probe.log")
            val classpath = listOf(AccountAddressNativeAbsenceProbe::class.java, AccountAddress::class.java,
                Unit::class.java, Ed25519::class.java).map {
                File(it.protectionDomain.codeSource.location.toURI()).absolutePath
            }.distinct().joinToString(File.pathSeparator)
            val process = ProcessBuilder(File(System.getProperty("java.home"), "bin/java").absolutePath,
                "-Djava.library.path=${directory.absolutePath}", "-cp", classpath,
                AccountAddressNativeAbsenceProbe::class.java.name)
                .redirectErrorStream(true).redirectOutput(output).start()
            assertTrue(process.waitFor(30, TimeUnit.SECONDS), "native absence probe did not exit")
            assertEquals(0, process.exitValue(), output.readText())
            assertEquals("8 native admission boundaries rejected missing owner", output.readText().trim())
        } finally {
            directory.deleteRecursively()
        }
    }
}

/** Fresh-process probe uses normal public SDK calls with a real valid Ed25519 fixture. */
object AccountAddressNativeAbsenceProbe {
    @JvmStatic
    fun main(args: Array<String>) {
        check(args.isEmpty())
        val key = "5f7cbf9a659cf123009e5b0c2cc0285dfa5ed76bedae07cd281af72706be9536"
            .chunked(2).map { it.toInt(16).toByte() }.toByteArray()
        // The 50-byte commitment of the key and its literal are computed in pure JVM code, so
        // only the native validator is missing from each boundary below.
        val canonical = AccountIdBytes.singleKey("ed25519", key).bytes
        val literal = AccountIdBytes.parse(canonical).toI105(753)
        val multihash = "ed0120" + key.joinToString("") { "%02x".format(it.toInt() and 255) }
        val boundaries = listOf<() -> Unit>(
            { AccountAddress.fromCanonicalBytes(canonical) },
            { AccountAddress.fromAccount(key, "ed25519") },
            { AccountAddress.parseEncoded(literal, 753) },
            { PublicKeyPayload(1, key) },
            { encodePublicKeyMultihash(1, key) },
            { compactPublicKeyPayload(1, key) },
            { decodePublicKeyLiteral(multihash) },
            { decodeCompactPublicKeyPayload(byteArrayOf(0) + key) },
        )
        for (operation in boundaries) {
            try {
                operation()
                error("native account admission unexpectedly succeeded")
            } catch (error: AccountAddressException) {
                check(error.code == AccountAddressErrorCode.NATIVE_BRIDGE_UNAVAILABLE) { error.codeValue }
            }
        }
        println("8 native admission boundaries rejected missing owner")
    }
}
