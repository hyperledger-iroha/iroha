package org.hyperledger.iroha.sdk.address

import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKeyAdmission
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertContentEquals
import kotlin.test.assertTrue

class AccountAddressTest {
    @Test
    fun canonicalIdentityRecognitionIsIndependentOfNativeAvailability() {
        for (algorithm in listOf("ed25519", "secp256k1", "bls_normal", "bls_small", "ml-dsa",
            "gost3410-2012-256-paramset-a", "gost3410-2012-256-paramset-b",
            "gost3410-2012-256-paramset-c", "gost3410-2012-512-paramset-a",
            "gost3410-2012-512-paramset-b", "sm2")) {
            val curve = curveIdForAlgorithm(algorithm).toInt() and 0xff
            assertEquals(algorithm, algorithmForCurveId(curve), algorithm)
        }
        for (alias in listOf("ed", "ED25519", "secp", "SECP256K1", "bls-normal", "bls-small", "gost256a", "gost512b", "sm-2", "SM2")) {
            val error = assertFailsWith<AccountAddressException> { AccountAddress.fromAccount(byteArrayOf(1), alias) }
            assertEquals(AccountAddressErrorCode.UNKNOWN_ALGORITHM, error.code, alias)
        }
    }

    @Test
    fun nativeAddressCategoriesAndCauseSurviveUnrelatedDiagnosticText() {
        for (category in listOf(AccountAddressErrorCode.DECODE_RESOURCE_LIMIT,
            AccountAddressErrorCode.UNSUPPORTED_IMPLEMENTATION,
            AccountAddressErrorCode.UNKNOWN_CURVE, AccountAddressErrorCode.INVALID_PUBLIC_KEY)) {
            val original = AccountAddressNativeException(category.code, "arbitrary text, not a code",
                "bls_normal", "public-key parsing")
            val mapped = original.toAccountAddressException()
            assertEquals(category, mapped.code)
            assertTrue(mapped.cause === original)
            assertEquals("bls_normal", original.algorithm)
            assertEquals("public-key parsing", original.operation)
        }
        assertEquals(AccountAddressErrorCode.NATIVE_BRIDGE_UNAVAILABLE,
            AccountAddressNativeException("ERR_UNKNOWN_NATIVE_CODE", "invalid", "", "").toAccountAddressException().code)
        val unknown = assertFailsWith<AccountAddressException> { AccountAddressNative.requireSingleSize(255, 32) }
        assertEquals(AccountAddressErrorCode.UNKNOWN_CURVE, unknown.code)
    }

    @Test
    fun multisigConstructionMatchesTheCommitmentVectorsForEveryMemberOrder() {
        val cases = NativeAccountFixtures.commitmentPositives.filter { it["class"] == "multisig" }
        assertEquals(listOf("V5", "V6", "V8"), cases.map { it["case_id"] })
        for (vector in cases) {
            val controller = vector["controller"] as Map<*, *>
            val original = (controller["members"] as List<*>).map {
                val member = it as Map<*, *>
                MultisigMemberPayload(
                    (member["curve_id"] as Number).toInt(),
                    (member["weight"] as Number).toInt(),
                    hex(member["public_key_hex"] as String),
                )
            }
            val canonical = hex(vector["id_hex"] as String)
            val i105 = (vector["i105"] as Map<*, *>)["sora"] as String
            for (rotation in original.indices) {
                for (members in listOf(original.drop(rotation) + original.take(rotation),
                    (original.drop(rotation) + original.take(rotation)).reversed())) {
                    val callerMembers = members.toMutableList()
                    val policy = MultisigPolicyPayload.of(1, (controller["threshold"] as Number).toInt(), callerMembers)
                    val address = AccountAddress.fromMultisigPolicy(policy)
                    assertContentEquals(canonical, address.canonicalBytes)
                    assertEquals(i105, address.toI105Default())
                    assertEquals(members, callerMembers)
                    assertEquals(members, policy.members)
                }
            }
        }
    }

    @Test
    fun multisigPoliciesRejectUnsupportedVersionsThresholdsAndDuplicates() {
        val members = listOf(
            MultisigMemberPayload(1, 1, TestEd25519Keys.publicKey(0x11)),
            MultisigMemberPayload(1, 2, TestEd25519Keys.publicKey(0x22)),
        )
        for (version in listOf(0, 2, 257)) {
            val error = assertFailsWith<AccountAddressException> {
                AccountAddress.fromMultisigPolicy(MultisigPolicyPayload.of(version, 2, members))
            }
            assertEquals(AccountAddressErrorCode.INVALID_MULTISIG_POLICY, error.code)
        }
        for (threshold in listOf(0, 4, 65537)) {
            val error = assertFailsWith<AccountAddressException> {
                AccountAddress.fromMultisigPolicy(MultisigPolicyPayload.of(1, threshold, members))
            }
            assertEquals(AccountAddressErrorCode.INVALID_MULTISIG_POLICY, error.code)
        }
        for (duplicateWeight in listOf(1, 2)) {
            assertFailsWith<AccountAddressException> {
                AccountAddress.fromMultisigPolicy(MultisigPolicyPayload.of(1, 2,
                    listOf(members[0], MultisigMemberPayload(1, duplicateWeight, members[0].publicKey))))
            }
        }
    }

    /**
     * Pure JVM: every parser, text and hex refusal of `fixtures/account/id_commitment_vectors.json`
     * reaches the caller with its `ERR_*` code before any native call. Hex is not an account
     * literal, so the hex vector is refused as a format.
     */
    @Test
    fun commitmentNegativeVectorsAreRefusedWithTheirCodesWithoutNative() {
        var checked = 0
        for (vector in NativeAccountFixtures.commitmentNegatives) {
            val name = vector["case_id"] as String
            if (vector["outcome"] != "error") continue
            val error = when (vector["layer"]) {
                "id_bytes" -> assertFailsWith<AccountAddressException>(name) {
                    AccountAddress.fromCanonicalBytes(hex(vector["input_hex"] as String))
                }
                "i105" -> assertFailsWith<AccountAddressException>(name) {
                    AccountAddress.fromI105(vector["input"] as String, (vector["chain_discriminant"] as Number).toInt())
                }
                "hex" -> {
                    val refused = assertFailsWith<AccountAddressException>(name) {
                        AccountAddress.parseEncoded(vector["input"] as String, null)
                    }
                    assertEquals(AccountAddressErrorCode.UNSUPPORTED_ADDRESS_FORMAT, refused.code, name)
                    checked++
                    continue
                }
                else -> continue
            }
            assertEquals(vector["expected_error"], error.codeValue, name)
            checked++
        }
        assertEquals(13, checked)
    }

    @Test
    fun i105LiteralsDecodeWithoutNativeUntilTheValidator() {
        val v1 = NativeAccountFixtures.commitmentPositives.single { it["case_id"] == "V1" }
        val literal = (v1["i105"] as Map<*, *>)["sora"] as String
        assertEquals(753, AccountAddress.detectI105Discriminant(literal))
        assertEquals(369, AccountAddress.detectI105Discriminant((v1["i105"] as Map<*, *>)["test"] as String))
        val wrongChain = assertFailsWith<AccountAddressException> { AccountAddress.fromI105(literal, 369) }
        assertEquals(AccountAddressErrorCode.UNEXPECTED_NETWORK_PREFIX, wrongChain.code)
        val badPrefix = assertFailsWith<AccountAddressException> { AccountAddress.fromI105(literal, 65536) }
        assertEquals(AccountAddressErrorCode.INVALID_I105_PREFIX, badPrefix.code)
        val oversized = assertFailsWith<AccountAddressException> {
            AccountAddress.fromI105("sora" + "1".repeat(AccountIdCommitment.MAX_I105_PAYLOAD_SYMBOLS + 1), null)
        }
        assertEquals(AccountAddressErrorCode.DECODE_RESOURCE_LIMIT, oversized.code)
    }

    @Test
    fun multisigKeyOrderingUsesAlgorithmNamesAndUnsignedFullPayloads() {
        val ed = MultisigMemberPayload(1, 1, byteArrayOf(0x7f, 1))
        val bls = MultisigMemberPayload(3, 1, byteArrayOf(0xff.toByte()))
        assertTrue(compareMultisigMemberKeys(bls, ed) < 0)
        assertTrue(compareMultisigMemberKeys(ed, MultisigMemberPayload(1, 1, byteArrayOf(0x80.toByte()))) < 0)
        assertTrue(compareMultisigMemberKeys(ed, MultisigMemberPayload(1, 1, byteArrayOf(0x7f, 2))) < 0)
        assertEquals(0, compareMultisigMemberKeys(ed, MultisigMemberPayload(1, 7, ed.publicKey)))
    }

    private fun hex(value: String): ByteArray = value.removePrefix("0x").chunked(2).map { it.toInt(16).toByte() }.toByteArray()

    @Test
    fun mixedI105LiteralRoundTripsToOriginalCanonicalPayload() {
        // V1 of `fixtures/account/id_commitment_vectors.json`, the RFC 8032 TEST 1 key.
        val literal =
            "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
        val address = AccountAddress.fromI105(literal, AccountAddress.DEFAULT_I105_DISCRIMINANT)
        assertEquals(
            "0x0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e177536156d6a62d923013882c2307bc486e10",
            address.canonicalHex(),
        )
        assertEquals(literal, address.toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT))
        val parsed = AccountIdCodec.parseField(literal, AccountAddress.DEFAULT_I105_DISCRIMINANT)
        assertEquals(address, parsed)
        val payload = AccountIdCodec.encodePayload(parsed, 0)
        val decoded = AccountIdCodec.decodePayload(payload, 0)
        assertEquals(literal, AccountIdCodec.renderField(decoded, AccountAddress.DEFAULT_I105_DISCRIMINANT))
        assertFailsWith<IllegalArgumentException> { AccountIdCodec.parseField(literal, 369) }
        assertFailsWith<IllegalArgumentException> { AccountIdCodec.decodePayload(payload + 0.toByte(), 0) }
    }

    @Test
    fun rejectsNonCanonicalFullwidthKanaPayload() {
        val literal =
            "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
        val nonCanonical = literal.replaceFirst("ｺ", "コ")

        val error = assertFailsWith<AccountAddressException> {
            AccountAddress.fromI105(nonCanonical, AccountAddress.DEFAULT_I105_DISCRIMINANT)
        }
        assertEquals(AccountAddressErrorCode.INVALID_I105_CHAR, error.code)
    }

    @Test
    fun rejectsRetiredDomainSelectorPrefix() {
        val canonical = AccountIdBytes.singleKey("ed25519", TestEd25519Keys.publicKey(0x01)).bytes
        val selectorPrefixed =
            byteArrayOf(canonical[0], 0x01) +
                ByteArray(12) { (it + 1).toByte() } +
                canonical.copyOfRange(1, canonical.size)

        val error = assertFailsWith<AccountAddressException> {
            AccountAddress.fromCanonicalBytes(selectorPrefixed)
        }
        assertEquals(AccountAddressErrorCode.INVALID_LENGTH, error.code)
    }

    @Test
    fun curveRegistryCoversAllCryptoAlgorithms() {
        assertEquals("secp256k1", algorithmForCurveId(0x04))
        assertEquals("bls_normal", algorithmForCurveId(0x03))
        assertEquals("bls_small", algorithmForCurveId(0x05))

        val secpKey = NativeAccountFixtures.singleKey("secp256k1")
        val secpAddress = AccountAddress.fromAccount(secpKey, "secp256k1")
        assertEquals(0x04, secpAddress.idBytes.curveId)
        assertEquals("secp256k1", AccountIdCodec.singleKeyAlgorithm(secpAddress))

        val blsKey = NativeAccountFixtures.singleKey("bls_normal")
        assertFailsWith<AccountAddressException> {
            AccountAddress.fromAccount(ByteArray(48) { 0xff.toByte() }, "bls_normal")
        }

        val blsAddress = AccountAddress.fromAccount(blsKey, "bls_normal")
        assertEquals(0x03, blsAddress.idBytes.curveId)

        val encoded = encodePublicKeyMultihash(0x04, secpKey)
        val decoded = assertNotNull(decodePublicKeyLiteral(encoded))
        assertEquals(0x04, decoded.curveId)
        assertEquals(secpKey.toList(), decoded.keyBytes.toList())

        val compact = compactPublicKeyPayload(0x04, secpKey)
        assertEquals(1, compact[0].toInt())
        val decodedCompact = assertNotNull(decodeCompactPublicKeyPayload(compact))
        assertEquals(0x04, decodedCompact.curveId)
        assertEquals(secpKey.toList(), decodedCompact.keyBytes.toList())
    }

    @Test
    fun protocolMlDsa65UsesOnlyCanonicalIdentity() {
        val key = ByteArray(MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH) { 0x02 }

        val address = AccountAddress.fromAccount(key, "ml-dsa")
        assertEquals(0x02, address.idBytes.curveId)
        val crossSuite = assertFailsWith<AccountAddressException> {
            AccountAddress.fromAccount(key, "ml-dsa-87")
        }
        assertEquals(AccountAddressErrorCode.INVALID_PUBLIC_KEY, crossSuite.code)

        for (algorithm in listOf(
            "mldsa", "ml_dsa", "mldsa65", "MLDSA65", "ml-dsa-65", "ML-DSA-65",
            "ml_dsa_65", "ML_DSA_65", "ml_dsa-65", "ML_DSA-65",
            "mldsa44",
            "ml-dsa-44",
            "ml_dsa_44",
            "ml_dsa-44",
            "mldsa87",
            "ml_dsa_87",
            "ml_dsa-87",
            "ml-dsa-\uFF16\uFF15",
            "ml\uFF0Ddsa-65",
        )) {
            val error = assertFailsWith<AccountAddressException> {
                AccountAddress.fromAccount(key, algorithm)
            }
            assertEquals(AccountAddressErrorCode.UNKNOWN_ALGORITHM, error.code)
        }
    }

    @Test
    fun fromAccountRejectsBlankOrPaddedCurveAlgorithmAliases() {
        val key = ByteArray(32) { 0x11 }
        for (algorithm in listOf(
            "",
            " ",
            " ed25519",
            "ed25519 ",
            "\ted25519",
            "ed25519\n",
            "\u00A0ed25519",
            "ed25519\u00A0",
        )) {
            val error = assertFailsWith<AccountAddressException> {
                AccountAddress.fromAccount(key, algorithm)
            }
            assertEquals(AccountAddressErrorCode.UNKNOWN_ALGORITHM, error.code)
        }
    }

    @Test
    fun fromAccountRejectsControlAndUnicodeConfusableCurveAlgorithmAliases() {
        val key = ByteArray(32) { 0x11 }
        for (algorithm in listOf(
            "future-curve",
            "ed\t25519",
            "ed\u200B25519",
            "\u0435d25519",
            "ml\uFF0Ddsa",
            "gost256\u0430",
        )) {
            val error = assertFailsWith<AccountAddressException> {
                AccountAddress.fromAccount(key, algorithm)
            }
            assertEquals(AccountAddressErrorCode.UNKNOWN_ALGORITHM, error.code)
        }
    }

    @Test
    fun longGostLabelsAreAcceptedByTheFixedV1Catalog() {
        val key = NativeAccountFixtures.singleKey("gost3410-2012-256-paramset-a")

        val address = AccountAddress.fromAccount(key, "gost3410-2012-256-paramset-a")
        assertEquals(0x0A, address.idBytes.curveId)
    }
}
