package org.hyperledger.iroha.sdk.tx

import java.io.File
import org.hyperledger.iroha.sdk.crypto.MlDsaPublicKeyAdmission
import org.hyperledger.iroha.sdk.crypto.SignatureAdmission
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/**
 * Every account curve builds a multisig signature that carries its `iroha_crypto::Algorithm`
 * wire tag, read from the Rust sources rather than restated here.
 */
class MultisigSignatureAlgorithmTagTest {
    @Test
    fun everyRustAccountCurveCarriesItsAlgorithmDiscriminant() {
        val expected = rustCurveWireTags()
        assertEquals(13, expected.size)
        for ((curveId, tag) in expected) {
            val member = MultisigSignature.fromCurveId(curveId, publicKeyFor(curveId), signatureFor(curveId))
            assertEquals(tag, member.algorithmTag, "curve 0x${Integer.toHexString(curveId)}")
            assertEquals(curveId, member.curveId)
        }
    }

    @Test
    fun unassignedCurveIdentifiersAreRefused() {
        val assigned = rustCurveWireTags().keys
        for (curveId in 0..0xFF) {
            if (curveId in assigned) continue
            assertFailsWith<IllegalArgumentException>("curve 0x${Integer.toHexString(curveId)}") {
                MultisigSignature.fromCurveId(curveId, ByteArray(32) { 0x42 }, ByteArray(64) { 0x24 })
            }
        }
    }

    private fun publicKeyFor(curveId: Int): ByteArray = when (curveId) {
        0x01 -> TestEd25519Keys.publicKey(0x31)
        0x02 -> ByteArray(MlDsaPublicKeyAdmission.PUBLIC_KEY_LENGTH) { 0x65 }
        0x10 -> ByteArray(MlDsaPublicKeyAdmission.ML_DSA_87_PUBLIC_KEY_LENGTH) { 0x57 }
        0x11 -> ByteArray(AIGIS_PUBLIC_KEY_LENGTH) { 0x17 }
        0x03 -> ByteArray(48) { 0x03 }
        0x05 -> ByteArray(96) { 0x05 }
        0x04 -> ByteArray(33) { 0x02 }
        0x0D, 0x0E -> ByteArray(128) { 0x0D }
        else -> ByteArray(64) { 0x0A }
    }

    private fun signatureFor(curveId: Int): ByteArray = when (curveId) {
        0x01 -> ByteArray(SignatureAdmission.ED25519_SIGNATURE_LENGTH) { 0x11 }
        0x02 -> ByteArray(SignatureAdmission.ML_DSA_65_SIGNATURE_LENGTH) { 0x22 }
        0x10 -> ByteArray(SignatureAdmission.ML_DSA_87_SIGNATURE_LENGTH) { 0x33 }
        0x11 -> ByteArray(SignatureAdmission.AIGIS_SIG2_SIGNATURE_LENGTH) { 0x44 }
        else -> ByteArray(64) { 0x55 }
    }

    private fun rustCurveWireTags(): Map<Int, Int> {
        val root = repoRoot()
        val algorithmSource = File(root, "crates/iroha_crypto/src/algorithm.rs").readText()
        val enumBody = Regex("""pub enum Algorithm \{(.*?)\n\}""", RegexOption.DOT_MATCHES_ALL)
            .find(algorithmSource)?.groupValues?.get(1)
            ?: error("algorithm.rs no longer defines `pub enum Algorithm`")
        val tags = Regex("""(?m)^\s*(\w+) = (\d+),""").findAll(enumBody)
            .associate { it.groupValues[1] to it.groupValues[2].toInt() }
        val curveSource = File(root, "crates/iroha_data_model/src/account/curve.rs").readText()
        val curveIds = Regex("""pub const (\w+): Self = Self\((\d+)\);""").findAll(curveSource)
            .associate { it.groupValues[1] to it.groupValues[2].toInt() }
        val fromAlgorithm = Regex(
            """pub const fn from_algorithm\(algorithm: Algorithm\) -> Self \{(.*?)\n    \}""",
            RegexOption.DOT_MATCHES_ALL,
        ).find(curveSource)?.groupValues?.get(1)
            ?: error("curve.rs no longer defines `CurveId::from_algorithm`")
        val arms = Regex("""Algorithm::(\w+) => Self::(\w+),""").findAll(fromAlgorithm)
            .map { it.groupValues[1] to it.groupValues[2] }
            .toList()
        assertEquals(tags.keys, arms.map { it.first }.toSet())
        return arms.associate { (variant, constant) -> curveIds.getValue(constant) to tags.getValue(variant) }
    }

    private fun repoRoot(): File {
        var dir = File("").absoluteFile
        while (!File(dir, "Cargo.toml").isFile) {
            dir = dir.parentFile ?: error("Could not locate the Iroha repository root (Cargo.toml)")
        }
        return dir
    }

    private companion object {
        /** `iroha_aigis::PUBLIC_KEY_BYTES`. */
        const val AIGIS_PUBLIC_KEY_LENGTH = 1_312
    }
}
