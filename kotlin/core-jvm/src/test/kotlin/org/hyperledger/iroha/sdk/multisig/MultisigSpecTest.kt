package org.hyperledger.iroha.sdk.multisig

import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotEquals
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload
import org.hyperledger.iroha.sdk.address.encodePublicKeyMultihash
import org.hyperledger.iroha.sdk.client.JsonParser
import org.hyperledger.iroha.sdk.core.model.instructions.MultisigRegisterInstruction
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys

/** Exercise the same policy and TTL contract before and after the account-ID switch. */
class MultisigSpecTest {
    private val first = MultisigMemberPayload(1, 1, TestEd25519Keys.publicKey(0x11))
    private val second = MultisigMemberPayload(1, 65535, TestEd25519Keys.publicKey(0x12))

    @Test
    fun policyJsonAndIdentityFollowCanonicalKeyOrder() {
        val inputs = mutableListOf(first, second)
        val policy = MultisigPolicyPayload.of(1, 65535, inputs)
        inputs.clear()
        val spec = MultisigSpec(policy, 60000)
        val reversed = MultisigPolicyPayload.of(1, 65535, listOf(second, first))
        val same = MultisigSpec(reversed, 60000)
        assertEquals(spec, same)
        assertEquals(spec.hashCode(), same.hashCode())
        val otherTtl = MultisigSpec(reversed, 1)
        assertNotEquals(spec, otherTtl)
        assertContentEquals(spec.accountAddress.canonicalBytes, otherTtl.accountAddress.canonicalBytes)
        val expectedMembers = listOf(first, second).sortedBy { encodePublicKeyMultihash(it.curveId, it.publicKey) }
            .map { mapOf("public_key" to encodePublicKeyMultihash(it.curveId, it.publicKey), "weight" to it.weight.toLong()) }
        val expected = mapOf(
            "policy" to mapOf("version" to 1L, "threshold" to 65535L, "members" to expectedMembers),
            "transaction_ttl_ms" to 60000L,
        )
        assertEquals(expected, JsonParser.parse(spec.toJson()))
        assertEquals(expected, JsonParser.parse(same.toJson(true)))
        assertEquals(Long.MAX_VALUE, spec.enforceProposalTtl(null, Long.MAX_VALUE).expiresAtMs)
        assertEquals(60000L, spec.previewProposalExpiry(60001, -1).expiresAtMs)
    }

    @Test
    fun invalidPolicyOrTtlIsRefused() {
        val policy = MultisigPolicyPayload.of(1, 1, listOf(first))
        assertFailsWith<IllegalArgumentException> { MultisigSpec(policy, 0) }
        assertFailsWith<IllegalArgumentException> { MultisigSpec(MultisigPolicyPayload.of(1, 1, emptyList()), 1) }
        for (invalid in listOf(
            MultisigPolicyPayload.of(2, 1, listOf(first)),
            MultisigPolicyPayload.of(1, 0, listOf(first)),
            MultisigPolicyPayload.of(1, 65536, listOf(second)),
            MultisigPolicyPayload.of(1, 2, listOf(first)),
            MultisigPolicyPayload.of(1, 1, listOf(first, first)),
            MultisigPolicyPayload.of(1, 1, listOf(MultisigMemberPayload(1, 65536, first.publicKey))),
        )) {
            assertFailsWith<IllegalArgumentException> { MultisigSpec(invalid, 1) }
        }
    }

    @Test
    fun registrationRequiresThePolicyAccountAndAnExactMemberList() {
        val spec = MultisigSpec(MultisigPolicyPayload.of(1, 2, listOf(first, second)), 1)
        val registration = MultisigRegisterInstruction(spec.accountAddress.toI105(369), spec)
        val args = registration.arguments
        val restored = MultisigRegisterInstruction.fromArguments(args)
        assertEquals(registration, restored)
        assertEquals(registration.hashCode(), restored.hashCode())
        val foreign = MultisigSpec(MultisigPolicyPayload.of(1, 1, listOf(first)), 1)
        val left = "spec.policy.members.0.public_key"
        val right = "spec.policy.members.1.public_key"
        for (invalid in listOf(
            args + ("account" to foreign.accountAddress.toI105(369)),
            args + ("spec.quorum" to "2"),
            args + ("spec.signatories.someone" to "1"),
            args + ("spec.policy.threshold" to "02"),
            args - right,
            args + (left to args.getValue(right)) + (right to args.getValue(left)),
            args + (left to args.getValue(right)),
        )) {
            assertFailsWith<IllegalArgumentException> { MultisigRegisterInstruction.fromArguments(invalid) }
        }
    }
}
