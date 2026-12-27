package org.hyperledger.iroha.sdk.crypto

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue
import org.hyperledger.iroha.sdk.address.AccountAddress
import org.hyperledger.iroha.sdk.address.AccountAddressErrorCode
import org.hyperledger.iroha.sdk.address.AccountAddressException
import org.hyperledger.iroha.sdk.address.MultisigMemberPayload
import org.hyperledger.iroha.sdk.address.MultisigPolicyPayload
import org.hyperledger.iroha.sdk.address.NativeAccountFixtures
import org.hyperledger.iroha.sdk.address.PublicKeyPayload
import org.hyperledger.iroha.sdk.core.model.NetworkId
import org.hyperledger.iroha.sdk.testing.TestEd25519Keys
import org.hyperledger.iroha.sdk.testing.TestNetworkIds

/**
 * Key admission without an account and the read-permission policy carrier
 * (`specs/account_id_commitment.md` section 6.7).
 */
class NativeAccountKeyAdmissionTest {
    private val network: NetworkId = TestNetworkIds.canonical()
    private val authority = "authority"
    private val reporter = "reporter"
    private val fee = "{}".toByteArray()

    @Test
    fun keysPastTheRustPayloadBoundAreRefusedBeforeTheBridge() {
        assertEquals(8_258, NativeSignerBridge.MAX_ACCOUNT_PUBLIC_KEY_BYTES)
        val error = assertFailsWith<AccountAddressException> { PublicKeyPayload(0x02, ByteArray(8_259) { 1 }) }
        assertEquals(AccountAddressErrorCode.INVALID_PUBLIC_KEY, error.code)
    }

    @Test
    fun theBridgeAdmitsAProtocolKeyAndClassifiesRefusals() {
        assertTrue(NativeSignerBridge.isNativeAvailable(), "connect_norito_bridge ABI 34 is required")
        val key = TestEd25519Keys.publicKey(0x41)
        assertEquals(0x01, PublicKeyPayload(0x01, key).curveId)
        for ((curveId, bytes, code) in listOf(
            Triple(0x01, ByteArray(32), AccountAddressErrorCode.INVALID_PUBLIC_KEY),
            Triple(0x01, key.copyOf(31), AccountAddressErrorCode.INVALID_PUBLIC_KEY),
            Triple(0x04, key, AccountAddressErrorCode.INVALID_PUBLIC_KEY),
        )) {
            assertEquals(code, assertFailsWith<AccountAddressException> { PublicKeyPayload(curveId, bytes) }.code)
        }
        val unknown = assertFailsWith<AccountAddressException> { PublicKeyPayload(0x7F, key) }
        assertEquals(AccountAddressErrorCode.UNKNOWN_CURVE, unknown.code)
    }

    @Test
    fun theBridgeForwardsOpaquePolicyBytesForNativeValidation() {
        val source = AccountAddress.fromAccount(TestEd25519Keys.publicKey(0x41), "ed25519").toI105Default()
        val error = assertFailsWith<IllegalArgumentException> {
            NativeSignerBridge.accountReadPermissionMultisigPayloadHash(
                network, source, byteArrayOf(0xff.toByte()), reporter, 1, 1L, fee,
            )
        }
        assertEquals("native account permission prehash rejected input (-4)", error.message)
    }

    @Test
    fun permissionPrehashAndFinalizationBindTheSameWalletAndChange() {
        // Rust checks this exact frame against fixture_key_pair(72) in the bridge tests.
        val file = generateSequence(File(".").canonicalFile) { it.parentFile }
            .map { File(it, "fixtures/account/read_permission_policy_v1.hex") }.first(File::isFile)
        val policy = NativeAccountFixtures.bytes(file.readText(Charsets.US_ASCII).trim())
        val seed = ByteArray(32)
        "connect-accel-test-seed".toByteArray().copyInto(seed)
        seed[31] = 72
        val algorithm = SigningAlgorithm.ED25519
        val (privateKey, publicKey) = NativeSignerBridge.keypairFromSeed(algorithm, seed)
        fun wallet(key: ByteArray): String = AccountAddress.fromMultisigPolicy(
            MultisigPolicyPayload.of(1, 1, listOf(MultisigMemberPayload(1, 1, key))),
        ).toI105Default()
        val authorityId = wallet(publicKey)
        val other = TestEd25519Keys.publicKey(73)
        val otherWallet = wallet(other)
        val reporterId = AccountAddress.fromAccount(other, "ed25519").toI105Default()
        val fees = """{"payer":"authority","value":{"charge_limits":[{"kind":{"kind":"nexus","value":null},"asset_definition_id":"4ZrjxJnU1jgnW1yRYdDEyMH8dCEi","max_amount":"10"}],"gas_limit":null}}""".toByteArray()
        val time = 1_700_000_000_000L
        fun prehash(id: String, change: Int) = NativeSignerBridge.accountReadPermissionMultisigPayloadHash(
            network, id, policy, reporterId, change, time, fees,
        )
        fun finalize(id: String, change: Int, signature: ByteArray) =
            NativeSignerBridge.finalizeAccountReadPermissionMultisig(
                network, id, policy, reporterId, change, time, fees, signature,
            )
        for (change in 1..2) {
            val hash = prehash(authorityId, change)
            val signature = NativeSignerBridge.signDetached(algorithm, privateKey, hash)
            val signed = finalize(authorityId, change, signature)
            assertTrue(signed.versionedSignedTransaction.isNotEmpty())
            assertFailsWith<IllegalArgumentException> { prehash(otherWallet, change) }
            assertFailsWith<IllegalArgumentException> { finalize(otherWallet, change, signature) }
            assertFailsWith<IllegalArgumentException> { finalize(authorityId, 3 - change, signature) }
        }
    }

    @Test
    fun theReadPermissionPolicyFrameIsBoundedBeforeTheBridge() {
        assertEquals(4_096, NativeSignerBridge.ACCOUNT_READ_PERMISSION_POLICY_MAX_BYTES)
        for (policy in listOf(ByteArray(0), ByteArray(4_097))) {
            assertFailsWith<IllegalArgumentException> {
                NativeSignerBridge.accountReadPermissionMultisigPayloadHash(network, authority, policy, reporter, 1, 1L, fee)
            }
            assertFailsWith<IllegalArgumentException> {
                NativeSignerBridge.finalizeAccountReadPermissionMultisig(
                    network, authority, policy, reporter, 1, 1L, fee, ByteArray(64) { 1 },
                )
            }
        }
    }
}
