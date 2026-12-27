package org.hyperledger.iroha.sdk.tx

import java.io.File
import org.hyperledger.iroha.sdk.address.AccountIdCommitment
import org.hyperledger.iroha.sdk.crypto.SigningAlgorithm
import org.hyperledger.iroha.sdk.tx.norito.AuthorityWitnessCodec
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith

/**
 * Every account curve's algorithm rides an authority witness as its `iroha_crypto::Algorithm`
 * wire tag and builds an account under its account curve identifier
 * (`specs/account_id_commitment.md` sections 3.1 and 5.2). Both mappings are read from the Rust
 * sources rather than restated here.
 */
class AuthorityWitnessAlgorithmTagTest {
    @Test
    fun everyRustAccountCurveHasOneWitnessAlgorithm() {
        val expected = rustCurveWireTags()
        assertEquals(13, expected.size)
        val tagOffset = algorithmTagOffset()
        for ((curveId, tag) in expected) {
            val algorithm = SigningAlgorithm.fromBridgeCode(tag)
            val name = "curve 0x${Integer.toHexString(curveId)}"
            assertEquals(curveId, AccountIdCommitment.curveIdOf(algorithm.wireName), name)
            val witness = AuthorityWitness.single(algorithm, KEY)
            val encoded = AuthorityWitnessCodec.encode(witness)
            assertEquals(tag, encoded[tagOffset].toInt() and 0xFF, name)
            assertEquals(witness, AuthorityWitnessCodec.decode(encoded), name)
        }
    }

    @Test
    fun unassignedWireTagsAreRefusedByTheWitnessDecoder() {
        val assigned = rustCurveWireTags().values.toSet()
        val tagOffset = algorithmTagOffset()
        val template = AuthorityWitnessCodec.encode(AuthorityWitness.single(SigningAlgorithm.ED25519, KEY))
        for (tag in 0..0xFF) {
            if (tag in assigned) continue
            val encoded = template.copyOf()
            encoded[tagOffset] = tag.toByte()
            assertFailsWith<IllegalArgumentException>("wire tag $tag") {
                AuthorityWitnessCodec.decode(encoded)
            }
        }
    }

    /** The offset of the low byte of a single-key witness's algorithm wire tag. */
    private fun algorithmTagOffset(): Int {
        val ed25519 = AuthorityWitnessCodec.encode(AuthorityWitness.single(SigningAlgorithm.ED25519, KEY))
        val mlDsa = AuthorityWitnessCodec.encode(AuthorityWitness.single(SigningAlgorithm.ML_DSA, KEY))
        assertEquals(ed25519.size, mlDsa.size)
        val differing = ed25519.indices.filter { ed25519[it] != mlDsa[it] }
        assertEquals(1, differing.size, "the two witnesses differ in their algorithm tag alone")
        return differing.single()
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
        /** Witness key bytes are carried unchecked, so any non-empty payload frames the tag. */
        val KEY = ByteArray(4) { 0x42 }
    }
}
