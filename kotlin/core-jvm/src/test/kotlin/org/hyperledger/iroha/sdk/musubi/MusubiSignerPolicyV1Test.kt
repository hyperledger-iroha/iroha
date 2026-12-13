package org.hyperledger.iroha.sdk.musubi

import java.nio.file.Files
import java.nio.file.Paths
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNull
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.address.compactPublicKeyPayload
import org.hyperledger.iroha.sdk.address.encodePublicKeyMultihash
import org.hyperledger.iroha.sdk.client.JsonEncoder
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.norito.NoritoAdapters
import org.hyperledger.iroha.sdk.norito.NoritoEncoder
import org.hyperledger.iroha.sdk.norito.NoritoHeader
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys

/** The `signer_policy` carried after the approvals of the three Musubi records (spec 6.2). */
class MusubiSignerPolicyV1Test {
    private fun key(seed: Int): String = encodePublicKeyMultihash(0x01, TestEd25519Keys.publicKey(seed))

    /** Three Ed25519 members in canonical order (algorithm name, then key bytes). */
    private fun canonicalMembers(): List<MusubiSignerPolicyMemberV1> =
        listOf(0x31, 0x32, 0x33)
            .map { seed -> MusubiSignerPolicyMemberV1(key(seed), seed - 0x30) }
            .sortedWith { left, right ->
                MusubiValidationV1.compareUnsignedBytes(left.publicKeyPayload, right.publicKeyPayload)
            }

    @Test
    fun policyFollowsTheRustMultisigPolicyRules() {
        val members = canonicalMembers()
        val policy = MusubiSignerPolicyV1(2, members)
        assertEquals(1, policy.version)
        assertEquals(members.map { it.publicKey }, policy.members.map { it.publicKey })

        assertFailsWith<IllegalArgumentException> { MusubiSignerPolicyV1(0, members) }
        assertFailsWith<IllegalArgumentException> { MusubiSignerPolicyV1(7, members) }
        assertFailsWith<IllegalArgumentException> { MusubiSignerPolicyV1(1, emptyList()) }
        assertFailsWith<IllegalArgumentException> { MusubiSignerPolicyV1(2, members.reversed()) }
        assertFailsWith<IllegalArgumentException> { MusubiSignerPolicyV1(2, listOf(members[0], members[0])) }
        assertFailsWith<IllegalArgumentException> { MusubiSignerPolicyMemberV1(key(0x31), 0) }
        assertFailsWith<IllegalArgumentException> { MusubiSignerPolicyMemberV1(key(0x31), 0x1_0000) }
        val nonCanonical = key(0x31).let { it.substring(0, 6) + it.substring(6).lowercase() }
        assertFailsWith<IllegalArgumentException> { MusubiSignerPolicyMemberV1(nonCanonical, 1) }
    }

    @Test
    fun policyJsonIsTheRustMultisigPolicyObject() {
        val policy = MusubiSignerPolicyV1(2, canonicalMembers())
        assertEquals(
            linkedMapOf(
                "version" to 1,
                "threshold" to 2,
                "members" to policy.members.map { linkedMapOf("public_key" to it.publicKey, "weight" to it.weight) },
            ),
            policy.wireValue(),
        )
    }

    /**
     * A record writes the `MultisigPolicy` layout that the account-id owner wrote inside a
     * multisig account id before the flip, whose bytes were pinned against Rust: the sized
     * version and threshold, then the sized member sequence, each member its sized compact public
     * key and sized weight. The account id now commits to the policy and no longer holds it, so
     * this reference encoder keeps that layout here.
     */
    @Test
    fun policyBytesAreTheRustMultisigPolicyLayout() {
        val policy = MusubiSignerPolicyV1(2, canonicalMembers())
        val flags = NoritoHeader.COMPACT_LEN
        val body = NoritoEncoder(flags)
        writeSized(body, NoritoEncoder(flags).also { NoritoAdapters.uint(8).encode(it, 1L) }.toByteArray())
        writeSized(body, NoritoEncoder(flags).also { NoritoAdapters.uint(16).encode(it, 2L) }.toByteArray())
        val members = NoritoEncoder(flags)
        members.writeCount(policy.members.size.toLong())
        for (member in policy.members) {
            val payload = member.memberPayload
            val encoded = NoritoEncoder(flags)
            writeSized(encoded, NoritoEncoder(flags).also {
                NoritoAdapters.byteVecAdapter().encode(it, compactPublicKeyPayload(payload.curveId, payload.publicKey))
            }.toByteArray())
            writeSized(encoded, NoritoEncoder(flags).also {
                NoritoAdapters.uint(16).encode(it, payload.weight.toLong())
            }.toByteArray())
            writeSized(members, encoded.toByteArray())
        }
        writeSized(body, members.toByteArray())
        assertContentEquals(body.toByteArray(), musubiSignerPolicyBareV1(policy))
    }

    private fun writeSized(encoder: NoritoEncoder, payload: ByteArray) {
        encoder.writeLength(payload.size.toLong(), true)
        encoder.writeBytes(payload)
    }

    /**
     * A single-key provider attestation carries an explicit null signer policy.
     * Removing the field makes the record invalid.
     */
    @Test
    fun providerAttestationRecordRequiresItsSignerPolicy() {
        val response = providerAttestationResponse()
        @Suppress("UNCHECKED_CAST")
        val attestation = response.getValue("attestation") as Map<String, Any?>
        assertTrue(attestation.containsKey("signer_policy"))
        assertNull(attestation["signer_policy"])
        val record = MusubiProviderBundleAttestationRecordV1.fromJsonBytes(JsonEncoder.encode(response).toByteArray())
        assertNull(record.attestation.signerPolicy)

        val withoutPolicy = LinkedHashMap(response).also {
            it["attestation"] = LinkedHashMap(attestation).also { copy -> copy.remove("signer_policy") }
        }
        val refused = assertFailsWith<IllegalArgumentException> {
            MusubiProviderBundleAttestationRecordV1.fromJsonBytes(JsonEncoder.encode(withoutPolicy).toByteArray())
        }
        assertTrue(refused.message!!.contains("unknown or missing fields"))
    }

    @Suppress("UNCHECKED_CAST")
    private fun providerAttestationResponse(): Map<String, Any?> {
        var root = Paths.get("").toAbsolutePath()
        while (!Files.isRegularFile(root.resolve("fixtures/musubi/sdk_v1.json"))) {
            root = requireNotNull(root.parent) { "native Musubi fixture is absent" }
        }
        val fixture = JsonParser.parse(
            String(Files.readAllBytes(root.resolve("fixtures/musubi/sdk_v1.json")), Charsets.UTF_8),
        ) as Map<String, Any?>
        val route = (fixture.getValue("routes") as List<*>).map { it as Map<String, Any?> }
            .single { it["path"] == "/v1/musubi/queries/provider-bundle-attestation" }
        return route.getValue("response") as Map<String, Any?>
    }
}
