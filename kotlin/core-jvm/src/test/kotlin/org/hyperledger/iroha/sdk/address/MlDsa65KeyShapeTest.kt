package org.hyperledger.iroha.sdk.address

import java.io.ByteArrayOutputStream
import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKey
import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKeyAdmission
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.norito.Varint
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.tx.AuthorityWitness
import org.hyperledger.iroha.sdk.tx.AuthorityWitnessMember
import org.hyperledger.iroha.sdk.tx.MultisigSignature
import org.hyperledger.iroha.sdk.tx.MultisigSignatures
import org.hyperledger.iroha.sdk.tx.SignedTransaction
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertIs
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class MlDsa65KeyShapeTest {
    @Test
    fun sharedValidatorAndRawKeyWrapperEnforceProtocolShape() {
        val valid = validMlDsa65Key()
        assertTrue(MlDsaPublicKeyAdmission.isValid(valid))
        assertContentEquals(valid, MlDsaPublicKey(valid).encoded)

        for ((name, invalid) in invalidMlDsa65Keys()) {
            assertFalse(MlDsaPublicKeyAdmission.isValid(invalid), name)
            assertFailsWith<IllegalArgumentException>(name) {
                MlDsaPublicKey(invalid)
            }
        }
    }

    @Test
    fun canonicalPeerIdLiteralNeedsTheExactMultihashSpellingAndKeyShape() {
        val canonical = canonicalMlDsa65Literal(validMlDsa65Key())
        assertTrue(canonical.startsWith("ee01a00f"))
        assertTrue(MlDsaPublicKeyAdmission.isCanonicalMlDsa65PeerId(canonical))
        assertTrue(MlDsaPublicKeyAdmission.isCanonicalMlDsa65PeerId("ml-dsa:$canonical"))
        val lettered = canonicalMlDsa65Literal(ByteArray(MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH) { 0xAB.toByte() })
        assertTrue(MlDsaPublicKeyAdmission.isCanonicalMlDsa65PeerId(lettered))

        for ((name, invalid) in invalidMlDsa65Keys()) {
            assertFalse(MlDsaPublicKeyAdmission.isCanonicalMlDsa65PeerId(canonicalMlDsa65Literal(invalid)), name)
        }
        for (literal in listOf(
            "",
            "ml-dsa:",
            "ml-dsa-87:$canonical",
            "bls_normal:$canonical",
            "ml-dsa:ml-dsa:$canonical",
            " $canonical",
            "$canonical ",
            "0x$canonical",
            canonical.dropLast(2),
            "${canonical}65",
            // Uppercase multihash header, and lowercase key hex.
            rawMlDsaLiteral(validMlDsa65Key()),
            lettered.lowercase(),
        )) {
            assertFalse(MlDsaPublicKeyAdmission.isCanonicalMlDsa65PeerId(literal), literal.take(24))
        }
    }

    @Test
    fun accountAddressCommitsToTheExtendedSingleKeyPreimageAndRejectsMalformedKeys() {
        run {
            val valid = validMlDsa65Key()
            val address = AccountAddress.fromAccount(valid, "ml-dsa")
            val canonical = address.canonicalBytes

            // Header 0x04, curve byte 0x02 (ML-DSA-65), then the digest of the preimage, which
            // uses the extended single-key tag because the key exceeds 255 bytes (section 3.2).
            assertEquals(AccountIdCommitment.ID_LENGTH, canonical.size)
            assertEquals(0x04, canonical[0].toInt() and 0xFF)
            assertEquals(0x02, canonical[1].toInt() and 0xFF)
            assertContentEquals(singleKeyPreimage(valid), AccountIdCommitment.singleKeyPreimage("ml-dsa", valid))
            assertContentEquals(
                AccountIdCommitment.digest(singleKeyPreimage(valid)),
                canonical.copyOfRange(2, canonical.size),
            )

            val fromCanonical = AccountAddress.fromCanonicalBytes(canonical)
            assertContentEquals(canonical, fromCanonical.canonicalBytes)
            assertEquals("ml-dsa", AccountIdCodec.singleKeyAlgorithm(fromCanonical))

            val i105 = address.toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT)
            val fromI105 = AccountAddress.fromI105(i105, AccountAddress.DEFAULT_I105_DISCRIMINANT)
            assertContentEquals(canonical, fromI105.canonicalBytes)
            assertEquals(i105, fromI105.toI105(AccountAddress.DEFAULT_I105_DISCRIMINANT))

            val validPolicy = MultisigPolicyPayload.of(
                1,
                1,
                listOf(MultisigMemberPayload(0x02, 1, valid)),
            )
            val multisigAddress = AccountAddress.fromMultisigPolicy(validPolicy)
            assertEquals(0x0C, multisigAddress.canonicalBytes[0].toInt() and 0xFF)
            assertEquals(0x00, multisigAddress.canonicalBytes[1].toInt() and 0xFF)
            assertContentEquals(
                AccountIdBytes.multisig(1, 1, listOf(AccountIdCommitmentMember("ml-dsa", valid, 1))).bytes,
                multisigAddress.canonicalBytes,
            )
            assertContentEquals(
                multisigAddress.canonicalBytes,
                AccountAddress.fromCanonicalBytes(multisigAddress.canonicalBytes).canonicalBytes,
            )

            for ((name, invalid) in invalidMlDsa65Keys()) {
                val constructionError = assertFailsWith<AccountAddressException>(name) {
                    AccountAddress.fromAccount(invalid, "ml-dsa")
                }
                assertEquals(AccountAddressErrorCode.INVALID_PUBLIC_KEY, constructionError.code, name)

                assertFailsWith<AccountAddressException>(name) {
                    AccountAddress.fromMultisigPolicy(
                        MultisigPolicyPayload.of(
                            1,
                            1,
                            listOf(MultisigMemberPayload(0x02, 1, invalid)),
                        ),
                    )
                }
            }

            val ed25519 = TestEd25519Keys.publicKey(0x42)
            assertEquals(
                0x01,
                AccountAddress.fromAccount(ed25519, "ed25519").canonicalBytes[1].toInt() and 0xFF,
            )
        }
    }

    /** Pure JVM: the parser refuses these bytes before any native call. */
    @Test
    fun canonicalDecodeRejectsHeaderCurveByteMismatches() {
        val ed25519Single = AccountIdBytes.singleKey("ed25519", TestEd25519Keys.publicKey(0x43)).bytes
        val mlDsaSingle = AccountIdBytes.singleKey("ml-dsa", validMlDsa65Key()).bytes
        val multisig = AccountIdBytes
            .multisig(1, 1, listOf(AccountIdCommitmentMember("ml-dsa", validMlDsa65Key(), 1)))
            .bytes

        assertEquals(0x04, ed25519Single[0].toInt() and 0xFF)
        assertEquals(0x04, mlDsaSingle[0].toInt() and 0xFF)
        assertEquals(0x0C, multisig[0].toInt() and 0xFF)

        assertCurveByteMismatch(ed25519Single.copyOf().apply { this[0] = 0x0C })
        assertCurveByteMismatch(mlDsaSingle.copyOf().apply { this[0] = 0x14 })
        assertCurveByteMismatch(multisig.copyOf().apply { this[0] = 0x04 })
    }

    /** Pure JVM: the parser refuses these bytes before any native call. */
    @Test
    fun canonicalDecodeRejectsReservedHeaderVersionsAndNormalization() {
        val canonical = AccountIdBytes.singleKey("ed25519", TestEd25519Keys.publicKey(0x44)).bytes
        for (version in 1..0b111) {
            val reserved = canonical.copyOf().apply { this[0] = ((version shl 5) or 0x04).toByte() }
            val error = assertFailsWith<AccountAddressException> {
                AccountAddress.fromCanonicalBytes(reserved)
            }
            assertEquals(AccountAddressErrorCode.INVALID_HEADER_VERSION, error.code)
        }
        for (normVersion in listOf(0, 1, 3)) {
            val reserved = canonical.copyOf().apply { this[0] = (normVersion shl 1).toByte() }
            val error = assertFailsWith<AccountAddressException> {
                AccountAddress.fromCanonicalBytes(reserved)
            }
            assertEquals(AccountAddressErrorCode.INVALID_NORM_VERSION, error.code)
        }
    }

    @Test
    fun publicKeyLiteralAndCompactCodecEnforceProtocolShape() {
        val valid = validMlDsa65Key()
        val literal = encodePublicKeyMultihash(0x02, valid)
        val decodedLiteral = assertNotNull(decodePublicKeyLiteral(literal))
        assertEquals(0x02, decodedLiteral.curveId)
        assertContentEquals(valid, decodedLiteral.keyBytes)
        assertContentEquals(valid, assertNotNull(decodePublicKeyLiteral("ml-dsa:$literal")).keyBytes)

        val compact = compactPublicKeyPayload(0x02, valid)
        assertEquals(4, compact[0].toInt() and 0xFF)
        val decodedCompact = assertNotNull(decodeCompactPublicKeyPayload(compact))
        assertEquals(0x02, decodedCompact.curveId)
        assertContentEquals(valid, decodedCompact.keyBytes)

        for ((name, invalid) in invalidMlDsa65Keys()) {
            val literalError = assertFailsWith<AccountAddressException>(name) {
                encodePublicKeyMultihash(0x02, invalid)
            }
            assertEquals(AccountAddressErrorCode.INVALID_PUBLIC_KEY, literalError.code, name)
            val compactError = assertFailsWith<AccountAddressException>(name) {
                compactPublicKeyPayload(0x02, invalid)
            }
            assertEquals(AccountAddressErrorCode.INVALID_PUBLIC_KEY, compactError.code, name)
            assertNull(decodePublicKeyLiteral(rawMlDsaLiteral(invalid)), name)
            assertNull(decodeCompactPublicKeyPayload(byteArrayOf(4) + invalid), name)
        }
    }

    @Test
    fun multisigWitnessAndBundleEnforceProtocolShape() {
        val valid = validMlDsa65Key()
        val signature = nonzeroBytes(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH)
        val transaction = mlDsaMultisigTransaction(valid, signature)
        val member = assertIs<AuthorityWitness.Multisig>(transaction.authorityWitness()).members.single()
        assertEquals(SigningAlgorithm.ML_DSA, member.algorithm)
        assertContentEquals(valid, member.key())
        assertTrue(mlDsaWitness(valid).binds(AccountAddress.fromMultisigPolicy(
            MultisigPolicyPayload.of(1, 1, listOf(MultisigMemberPayload(0x02, 1, valid))),
        )))

        // The witness carries key bytes unchecked; binding admits the key and builds no account
        // from an inadmissible one (`specs/account_id_commitment.md` section 5.1).
        for ((name, invalid) in invalidMlDsa65Keys()) {
            assertFailsWith<AccountAddressException>(name) { mlDsaWitness(invalid).account() }
            assertFalse(mlDsaWitness(invalid).binds(AccountAddress.fromMultisigPolicy(
                MultisigPolicyPayload.of(1, 1, listOf(MultisigMemberPayload(0x02, 1, valid))),
            )), name)
        }

        val invalidSignatures = listOf(
            "1 byte" to nonzeroBytes(1),
            "64 bytes" to nonzeroBytes(64),
            "3308 bytes" to nonzeroBytes(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH - 1),
            "3310 bytes" to nonzeroBytes(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH + 1),
            "all-zero" to ByteArray(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH),
        )
        for ((name, invalidSignature) in invalidSignatures) {
            assertFailsWith<IllegalArgumentException>(name) {
                mlDsaMultisigTransaction(valid, invalidSignature)
            }
        }
    }

    private fun mlDsaWitness(key: ByteArray): AuthorityWitness =
        AuthorityWitness.multisig(1, 1, listOf(AuthorityWitnessMember(SigningAlgorithm.ML_DSA, key, 1)))

    /** A one-member ML-DSA-65 multisig transaction whose primary and only bundle entry is [signature]. */
    private fun mlDsaMultisigTransaction(memberKey: ByteArray, signature: ByteArray): SignedTransaction =
        SignedTransaction.builder()
            .setEncodedPayload(byteArrayOf(0))
            .setSignature(signature)
            .setAuthorityWitness(mlDsaWitness(memberKey))
            .setSchemaName("iroha.test.SignedTransaction")
            .setMultisigSignatures(MultisigSignatures.of(MultisigSignature(0, signature)))
            .build()

    private fun nonzeroBytes(length: Int): ByteArray =
        ByteArray(length) { ((it % 251) + 1).toByte() }

    /** The section 3.2 single-key preimage of an ML-DSA-65 key, built independently. */
    private fun singleKeyPreimage(publicKey: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        out.write(0x04)
        out.write(0x02)
        out.write(0x02)
        out.write((publicKey.size shr 8) and 0xFF)
        out.write(publicKey.size and 0xFF)
        out.write(publicKey, 0, publicKey.size)
        return out.toByteArray()
    }

    private fun assertCurveByteMismatch(canonical: ByteArray) {
        val error = assertFailsWith<AccountAddressException> {
            AccountAddress.fromCanonicalBytes(canonical)
        }
        assertEquals(AccountAddressErrorCode.INVALID_CURVE_BYTE, error.code)
    }

    /** The Rust spelling: lowercase multihash varints, then the key in uppercase hex. */
    private fun canonicalMlDsa65Literal(publicKey: ByteArray): String =
        (Varint.encode(0xEEL) + Varint.encode(publicKey.size.toLong()))
            .joinToString("") { "%02x".format(it.toInt() and 0xFF) } +
            publicKey.joinToString("") { "%02X".format(it.toInt() and 0xFF) }

    private fun rawMlDsaLiteral(publicKey: ByteArray): String {
        val encoded =
            Varint.encode(0xEEL) +
                Varint.encode(publicKey.size.toLong()) +
                publicKey
        return encoded.joinToString("") { "%02X".format(it.toInt() and 0xFF) }
    }

    private fun validMlDsa65Key(): ByteArray =
        ByteArray(MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH) { 0x65 }

    private fun invalidMlDsa65Keys(): List<Pair<String, ByteArray>> = listOf(
        "empty" to ByteArray(0),
        "32-byte" to ByteArray(32) { 0x20 },
        "ML-DSA-44-sized" to ByteArray(1_312) { 0x44 },
        "one byte short" to ByteArray(1_951) { 0x64 },
        "one byte long" to ByteArray(1_953) { 0x66 },
        "ML-DSA-87-sized" to ByteArray(2_592) { 0x87.toByte() },
        "all-zero" to ByteArray(MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH),
    )
}
